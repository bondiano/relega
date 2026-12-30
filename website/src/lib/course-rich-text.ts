import manifest from './course-symbol-manifest.json';
import { escapeHtml } from './rich-text';
import { withBase, type Locale } from './site';

export interface CourseRichTextOptions {
  /**
   * Render framework symbols as `<a>` links to API / guide docs.
   * Set to `false` inside interactive containers such as `<button>` (quiz options)
   * or `<a>` (syllabus cards) to keep HTML valid.
   */
  linkify?: boolean;
  /**
   * Attach `data-sym` hover metadata so the LSP hover card activates on hover/focus.
   * Defaults to `true`. Set to `false` inside large navigation link cards where a
   * hover card would interfere with clicking the card.
   */
  hover?: boolean;
}

interface ManifestItemSpec {
  crate: string;
  docSlug?: string;
}

interface ManifestQualifiedSpec {
  crate: string;
  item?: string;
  member?: string;
  mod?: string;
  docSlug?: string;
}

interface ManifestInternalSpec {
  crate: string;
  module: string;
  file: string;
  docSlug?: string;
}

interface ManifestDslSpec {
  crate: string;
  module: string;
  sig: string;
  doc: string;
  file: string;
  line: number;
  docSlug?: string;
  apiItem?: string;
}

interface SymbolManifest {
  crateGuides: Record<string, string>;
  items: Record<string, ManifestItemSpec>;
  qualifiedOnly: Record<string, ManifestQualifiedSpec>;
  internals: Record<string, ManifestInternalSpec>;
  dslMarkers: Record<string, ManifestDslSpec>;
  aliases: Record<string, string>;
}

const MANIFEST = manifest as SymbolManifest;

const KNOWN_CRATES = new Set<string>([
  ...Object.keys(MANIFEST.crateGuides),
  'relega-telegram-client',
  'relega-telegram-http',
  'relega-telegram-reqwest',
  'relega-telegram-types',
  'relega-telegram-ureq',
  'relega-telegram-webapp',
  'relega-discord-activities',
  'relega-discord-cache',
  'relega-discord-client',
  'relega-discord-gateway',
  'relega-discord-http',
  'relega-discord-ratelimit',
  'relega-discord-reqwest',
  'relega-discord-types',
  'relega-discord-ureq',
  'relega-discord-voice',
]);

const FOREIGN_PREFIXES = new Set([
  'std',
  'core',
  'alloc',
  'tokio',
  'tokio_stream',
  'futures',
  'serde',
  'tracing',
  'rayon',
  'mpsc',
  'oneshot',
  'Result',
  'Option',
  'Duration',
  'StatusCode',
]);

export interface ResolvedSymbol {
  /** Canonical key in `/api-data/lsp-hover.json` (or `crate:<name>`). */
  symId: string;
  /** Localized documentation URL (API explorer or Starlight guide). */
  href: string;
}

function apiCrateUrl(locale: Locale, crateName: string, item?: string, mod?: string): string {
  const prefix = locale === 'ru' ? '/ru' : '';
  const base = withBase(`${prefix}/api/#crate/${encodeURIComponent(crateName)}`);
  if (item) return `${base}/item/${encodeURIComponent(item)}`;
  if (mod) return `${base}/mod/${encodeURIComponent(mod)}`;
  return base;
}

function guideUrl(locale: Locale, docSlug: string): string {
  const prefix = locale === 'ru' ? '/ru' : '';
  if (!docSlug) return withBase(`${prefix}/docs/`);
  return withBase(`${prefix}/docs/${docSlug}/`);
}

function normalizeCrateName(raw: string): string {
  return raw.replace(/_/g, '-');
}

/**
 * Resolve a single Rust/Relega identifier or path to its canonical LSP symbol id
 * and localized documentation URL, or `null` if it is not a Relega framework symbol.
 */
export function resolveFrameworkSymbol(token: string, locale: Locale): ResolvedSymbol | null {
  const trimmed = token.trim();
  if (!trimmed) return null;

  // 1. Follow explicit aliases first (e.g. `DropOldest` -> `OverflowPolicy::DropOldest`)
  const aliased = MANIFEST.aliases[trimmed];
  if (aliased) {
    return resolveFrameworkSymbol(aliased, locale);
  }

  // 2. Exact crate name (`relega`, `relega-tokio`, `relega_tokio`, etc.)
  const asCrate = normalizeCrateName(trimmed);
  if (KNOWN_CRATES.has(asCrate) && (trimmed.includes('-') || trimmed === 'relega')) {
    return {
      symId: `crate:${asCrate}`,
      href: apiCrateUrl(locale, asCrate),
    };
  }

  // 3. Qualified-only manifest entries (`relega-cluster::sim::Network`, `Event::Persisted`, `Context::wait`)
  const normalizedPath = trimmed.replace(/^relega_[a-z0-9_]+/, (m) => normalizeCrateName(m));
  const qSpec = MANIFEST.qualifiedOnly[normalizedPath] ?? MANIFEST.qualifiedOnly[trimmed];
  if (qSpec) {
    return {
      symId: normalizedPath in MANIFEST.qualifiedOnly ? normalizedPath : trimmed,
      href: qSpec.item
        ? apiCrateUrl(locale, qSpec.crate, qSpec.item)
        : apiCrateUrl(locale, qSpec.crate, undefined, qSpec.mod),
    };
  }

  // 4. Crate-internal runtime structs (`InFlightBudget`, `WorkerScheduler`, `PendingTurnSet`, `FlightRecorder`)
  const intSpec = MANIFEST.internals[trimmed];
  if (intSpec) {
    return {
      symId: trimmed,
      href: intSpec.docSlug ? guideUrl(locale, intSpec.docSlug) : apiCrateUrl(locale, intSpec.crate),
    };
  }

  // 5. Durable flow DSL suspension markers (`sleep!`, `wait_text!`)
  const dslSpec = MANIFEST.dslMarkers[trimmed];
  if (dslSpec) {
    return {
      symId: trimmed,
      href: dslSpec.docSlug
        ? guideUrl(locale, dslSpec.docSlug)
        : apiCrateUrl(locale, dslSpec.crate, dslSpec.apiItem),
    };
  }

  // 6. Direct top-level framework item (`OverflowPolicy`, `Registry`, `durable_flow!`, `rank_candidates`)
  const itemSpec = MANIFEST.items[trimmed];
  if (itemSpec) {
    return {
      symId: trimmed,
      href: apiCrateUrl(locale, itemSpec.crate, trimmed),
    };
  }

  // 7. `Type::Member` where `Type` is a registered Relega item (enum variant, struct field, or method)
  const tmMatch = trimmed.match(/^([A-Za-z_][A-Za-z0-9_]*)::([A-Za-z_][A-Za-z0-9_]*)$/);
  if (tmMatch) {
    const [, typeName, memberName] = tmMatch;
    const parentSpec = MANIFEST.items[typeName];
    if (parentSpec) {
      return {
        symId: `${typeName}::${memberName}`,
        href: apiCrateUrl(locale, parentSpec.crate, typeName),
      };
    }
  }

  // 8. Crate-qualified paths (`relega-tokio::Actors`, `relega_testing::Gate`, `relega_core::domain::Aggregate`)
  const segs = trimmed.split('::');
  if (segs.length >= 2) {
    const headCrate = normalizeCrateName(segs[0]);
    if (KNOWN_CRATES.has(headCrate)) {
      const last = segs[segs.length - 1];
      const prev = segs.length >= 3 ? segs[segs.length - 2] : '';

      // `relega_tokio::Actors::try_tell` -> `Actors::try_tell`
      if (prev && MANIFEST.items[prev]) {
        return {
          symId: `${prev}::${last}`,
          href: apiCrateUrl(locale, headCrate, prev),
        };
      }
      // `relega_testing::Gate` or `relega_core::domain::Aggregate`
      if (MANIFEST.items[last]) {
        return {
          symId: last,
          href: apiCrateUrl(locale, headCrate, last),
        };
      }
      // `relega-cluster::sim` (crate + module)
      const modPath = segs.slice(1).join('::');
      const qualifiedMod = `${headCrate}::${modPath}`;
      if (MANIFEST.qualifiedOnly[qualifiedMod]) {
        const mSpec = MANIFEST.qualifiedOnly[qualifiedMod];
        return {
          symId: qualifiedMod,
          href: mSpec.item
            ? apiCrateUrl(locale, mSpec.crate, mSpec.item)
            : apiCrateUrl(locale, mSpec.crate, undefined, mSpec.mod),
        };
      }
      // Generic fallback to crate + item or module (LSP hover can fetch crate JSON on demand)
      const looksLikeItem = /^[A-Z]/.test(last) || last.endsWith('!');
      if (looksLikeItem) {
        return {
          symId: `${headCrate}::${last}`,
          href: apiCrateUrl(locale, headCrate, last),
        };
      }
      return {
        symId: `crate:${headCrate}`,
        href: apiCrateUrl(locale, headCrate, undefined, modPath),
      };
    }
  }

  return null;
}

function renderSymbolNode(
  displayText: string,
  resolved: ResolvedSymbol,
  opts: Required<CourseRichTextOptions>,
): string {
  const safe = escapeHtml(displayText);
  const symAttr = opts.hover ? ` data-sym="${escapeHtml(resolved.symId)}"` : '';
  if (opts.linkify) {
    return `<a class="relega-sym" href="${escapeHtml(resolved.href)}"${symAttr}>${safe}</a>`;
  }
  if (opts.hover) {
    return `<span class="relega-sym relega-sym--static"${symAttr}>${safe}</span>`;
  }
  return safe;
}

/**
 * Format a single backtick code span, linking Relega framework symbols inside it
 * (including braced groups like `OverflowPolicy::{Reject, DropOldest, Coalesce}`,
 * qualified paths, enum patterns, and expressions) while preserving non-Relega Rust
 * code as clean unlinked inline code chips.
 */
function renderCodeSpan(
  rawCode: string,
  locale: Locale,
  opts: Required<CourseRichTextOptions>,
): string {
  // Fast path 1: entire span resolves as one symbol
  const direct = resolveFrameworkSymbol(rawCode, locale);
  if (direct) {
    const inner = renderSymbolNode(rawCode, direct, opts);
    const cls = opts.linkify || opts.hover ? 'inline-code inline-code--sym' : 'inline-code';
    return `<code class="${cls}">${inner}</code>`;
  }

  // Fast path 2: braced enum/path group `OverflowPolicy::{Reject, DropOldest, Coalesce}`
  const braced = rawCode.match(/^([A-Za-z_][A-Za-z0-9_]*)::\{([^}]+)\}$/);
  if (braced) {
    const [, typeName, body] = braced;
    const parentRes = resolveFrameworkSymbol(typeName, locale);
    if (parentRes) {
      const parts = body.split(/(\s*,\s*)/);
      const renderedMembers = parts
        .map((part) => {
          const id = part.trim();
          if (!id || id === ',') return `<span class="sym-punct">${escapeHtml(part)}</span>`;
          const mRes = resolveFrameworkSymbol(`${typeName}::${id}`, locale);
          return mRes ? renderSymbolNode(part, mRes, opts) : escapeHtml(part);
        })
        .join('');
      const parentHtml = renderSymbolNode(typeName, parentRes, opts);
      return `<code class="inline-code inline-code--compound">${parentHtml}<span class="sym-punct">::{</span>${renderedMembers}<span class="sym-punct">}</span></code>`;
    }
  }

  // Fast path 3: slash shorthand `Aggregate::decide/evolve`
  const slash = rawCode.match(/^([A-Za-z_][A-Za-z0-9_]*)::([A-Za-z_][A-Za-z0-9_]*)\/([A-Za-z_][A-Za-z0-9_]*)$/);
  if (slash) {
    const [, typeName, firstM, secondM] = slash;
    const parentRes = resolveFrameworkSymbol(typeName, locale);
    if (parentRes) {
      const r1 = resolveFrameworkSymbol(`${typeName}::${firstM}`, locale);
      const r2 = resolveFrameworkSymbol(`${typeName}::${secondM}`, locale);
      const pHtml = renderSymbolNode(typeName, parentRes, opts);
      const m1Html = r1 ? renderSymbolNode(firstM, r1, opts) : escapeHtml(firstM);
      const m2Html = r2 ? renderSymbolNode(secondM, r2, opts) : escapeHtml(secondM);
      return `<code class="inline-code inline-code--compound">${pHtml}<span class="sym-punct">::</span>${m1Html}<span class="sym-punct">/</span>${m2Html}</code>`;
    }
  }

  // Fast path 4: `ctx.wait().arm(...)`
  if (rawCode.startsWith('ctx.wait().arm')) {
    const waitRes = resolveFrameworkSymbol('Context::wait', locale);
    const armRes = resolveFrameworkSymbol('WaitHandle::arm', locale);
    if (waitRes && armRes) {
      const rest = rawCode.slice('ctx.wait().arm'.length);
      return `<code class="inline-code inline-code--compound">ctx.${renderSymbolNode('wait', waitRes, opts)}().${renderSymbolNode('arm', armRes, opts)}${escapeHtml(rest)}</code>`;
    }
  }

  // Guard: skip linking inside foreign std/tokio/etc. qualified paths (`std::thread::sleep`, `tokio::time::sleep(...)`)
  const foreignHead = rawCode.match(/^([A-Za-z_][A-Za-z0-9_]*)::/);
  if (foreignHead && FOREIGN_PREFIXES.has(foreignHead[1])) {
    return `<code class="inline-code">${escapeHtml(rawCode)}</code>`;
  }

  // General tokenizer for compound Rust expressions containing Relega symbols:
  // e.g. `Ok(Change::Set(next))`, `Ok(Change::Set | SetAndReply)`, `Actor<S, M>`,
  // `ActorSystem::shutdown(grace)`, `decide -> evolve`, `reconcile_unknown(ConfirmDelivered)`
  const tokenRe =
    /#\[durable_dialog\]|(?:relega[-_][a-z0-9_-]*(?:::[A-Za-z_][A-Za-z0-9_]*)+)|(?:[A-Za-z_][A-Za-z0-9_]*::[A-Za-z_][A-Za-z0-9_]*(?:\s*\|\s*[A-Za-z_][A-Za-z0-9_]*)*)|(?:[A-Za-z_][A-Za-z0-9_]*!?)/g;

  let out = '';
  let lastIdx = 0;
  let linkedAny = false;
  let match: RegExpExecArray | null;

  while ((match = tokenRe.exec(rawCode)) !== null) {
    const tok = match[0];
    const start = match.index;
    const end = start + tok.length;

    if (start > lastIdx) {
      out += escapeHtml(rawCode.slice(lastIdx, start));
    }

    // Do not link tokens that are immediately preceded by `.` or `"` or `'` (field/string/lifetime)
    const prevChar = start > 0 ? rawCode[start - 1] : '';
    const nextChar = end < rawCode.length ? rawCode[end] : '';

    if (prevChar === '.' || prevChar === '"' || prevChar === "'" || nextChar === '"') {
      out += escapeHtml(tok);
      lastIdx = end;
      continue;
    }

    // Pattern `Change::Set | SetAndReply`
    if (tok.includes('::') && tok.includes('|')) {
      const [head, ...alts] = tok.split(/\s*\|\s*/);
      const [typeName, firstVariant] = head.split('::');
      const parentRes = resolveFrameworkSymbol(typeName, locale);
      if (parentRes) {
        linkedAny = true;
        const firstRes = resolveFrameworkSymbol(`${typeName}::${firstVariant}`, locale);
        let seg = `${renderSymbolNode(typeName, parentRes, opts)}<span class="sym-punct">::</span>${
          firstRes ? renderSymbolNode(firstVariant, firstRes, opts) : escapeHtml(firstVariant)
        }`;
        for (const alt of alts) {
          const altRes = resolveFrameworkSymbol(`${typeName}::${alt}`, locale);
          seg += `<span class="sym-punct"> | </span>${
            altRes ? renderSymbolNode(alt, altRes, opts) : escapeHtml(alt)
          }`;
        }
        out += seg;
        lastIdx = end;
        continue;
      }
    }

    // Skip bare identifiers inside foreign `foo::bar` paths
    if (tok.includes('::')) {
      const prefix = tok.split('::')[0];
      if (FOREIGN_PREFIXES.has(prefix)) {
        out += escapeHtml(tok);
        lastIdx = end;
        continue;
      }
    }

    // Avoid linking bare `key` / `event` / etc. — only resolve tokens in our manifest
    const resolved = resolveFrameworkSymbol(tok, locale);
    if (resolved) {
      linkedAny = true;
      out += renderSymbolNode(tok, resolved, opts);
    } else {
      out += escapeHtml(tok);
    }

    lastIdx = end;
  }

  if (lastIdx < rawCode.length) {
    out += escapeHtml(rawCode.slice(lastIdx));
  }

  if (!linkedAny) {
    return `<code class="inline-code">${escapeHtml(rawCode)}</code>`;
  }
  return `<code class="inline-code inline-code--compound">${out}</code>`;
}

/**
 * Formats course prose safely:
 * - Escapes HTML (preserving Rust generics like `Arc<Mutex<T>>` and `Result<Event, Rejection>`)
 * - Renders `` `backtick` `` spans as precision inline code chips
 * - Automatically links Relega framework crates, types, enum variants, methods, macros, and
 *   internal runtime primitives to their API Reference / Guide docs and attaches `data-sym`
 *   attributes for the IDE-style LSP hover popover.
 */
export function formatCourseText(
  text: string,
  locale: Locale,
  options?: CourseRichTextOptions,
): string {
  const opts: Required<CourseRichTextOptions> = {
    linkify: options?.linkify ?? true,
    hover: options?.hover ?? true,
  };

  let out = '';
  let lastIdx = 0;
  const re = /`([^`]+)`/g;
  let m: RegExpExecArray | null;

  while ((m = re.exec(text)) !== null) {
    if (m.index > lastIdx) {
      out += escapeHtml(text.slice(lastIdx, m.index));
    }
    out += renderCodeSpan(m[1], locale, opts);
    lastIdx = m.index + m[0].length;
  }

  if (lastIdx < text.length) {
    out += escapeHtml(text.slice(lastIdx));
  }
  return out;
}

/**
 * Strips inline markdown backticks for plain-text contexts such as `<title>`,
 * `<meta name="description">`, and HTML `title` / `alt` attributes.
 */
export function stripCodeTicks(text: string): string {
  return text.replace(/`([^`]+)`/g, '$1');
}
