/**
 * Rehype plugin that transforms inline `<code>` spans across all Starlight
 * documentation pages (`/docs/**` and `/ru/docs/**`) so Relega framework crates,
 * types, enums, traits, macros, variants, functions, methods, and internal runtime
 * components become clickable API/docs links with IDE-style LSP hover popovers.
 *
 * Reads the build-time symbol table emitted by `scripts/build-api-data.mjs`
 * (`website/public/api-data/doc-symbols.json`). Zero bytes of the table are shipped
 * to the browser; hover metadata loads lazily from `/api-data/crates/<crate>.json`
 * and `/api-data/lsp-hover.json`.
 */

import { existsSync, readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const DOC_SYMBOLS_PATH = path.resolve(__dirname, '..', '..', 'public', 'api-data', 'doc-symbols.json');
const SITE_BASE = '/relega';

const DEFAULT_CRATE_PRIORITY = [
  'relega-core',
  'relega',
  'relega-tokio',
  'relega-storage',
  'relega-flow',
  'relega-macros',
  'relega-telegram-client',
  'relega-telegram-reqwest',
  'relega-telegram-types',
  'relega-telegram-http',
  'relega-telegram-webapp',
  'relega-telegram-ureq',
  'relega-cluster-net',
  'relega-cluster',
  'relega-agent',
  'relega-mcp',
  'relega-a2a',
  'relega-omni',
  'relega-testing',
  'relega-sqlite',
  'relega-postgres',
  'relega-redis',
  'relega-axum',
  'relega-i18n',
  'relega-otel',
  'relega-observer',
  'relega-inspect',
  'relega-inspect-wire',
  'relega-device',
  'relega-discord',
  'relega-discord-client',
  'relega-discord-types',
  'relega-discord-gateway',
  'relega-discord-http',
  'relega-discord-reqwest',
  'relega-discord-ureq',
  'relega-discord-cache',
  'relega-discord-ratelimit',
  'relega-discord-voice',
  'relega-discord-activities',
  'relega-cluster-telegram',
  'relega-cluster-discord',
  'relega-observer-wasm',
];

const DISCORD_CRATE_PRIORITY = [
  'relega-discord',
  'relega-discord-client',
  'relega-discord-types',
  'relega-discord-gateway',
  'relega-discord-http',
  'relega-discord-reqwest',
  'relega-discord-ureq',
  'relega-discord-cache',
  'relega-discord-ratelimit',
  'relega-discord-voice',
  'relega-discord-activities',
  'relega-macros',
  ...DEFAULT_CRATE_PRIORITY,
];

const FOREIGN_PREFIXES = new Set([
  'std',
  'core',
  'alloc',
  'tokio',
  'tokio_stream',
  'futures',
  'serde',
  'serde_json',
  'reqwest',
  'ureq',
  'axum',
  'tower',
  'hyper',
  'http',
  'tracing',
  'sqlx',
  'schemars',
  'rmcp',
  'rayon',
  'teloxide',
  'dptree',
  'aiogram',
  'grammy',
  'telega',
  'env',
  'fs',
  'io',
  'net',
  'sync',
  'time',
  'fmt',
  'str',
  'mem',
  'ptr',
  'pin',
  'task',
  'mpsc',
  'oneshot',
  'Result',
  'Option',
  'Duration',
  'StatusCode',
  'Vec',
  'String',
  'Arc',
  'Box',
]);

// Generic or std PascalCase names that must NEVER be auto-linked when bare/unqualified
const BARE_PASCAL_DENY = new Set([
  'String',
  'Vec',
  'Option',
  'Result',
  'Box',
  'Arc',
  'Rc',
  'Cell',
  'RefCell',
  'Mutex',
  'RwLock',
  'Pin',
  'Future',
  'Stream',
  'Send',
  'Sync',
  'Clone',
  'Copy',
  'Debug',
  'Default',
  'Display',
  'Error',
  'From',
  'Into',
  'TryFrom',
  'TryInto',
  'FromStr',
  'Deref',
  'Drop',
  'Iterator',
  'Hash',
  'Eq',
  'PartialEq',
  'Ord',
  'PartialOrd',
  'Serialize',
  'Deserialize',
  'Json',
  'Value',
  'Duration',
  'Instant',
  'Path',
  'PathBuf',
  'SocketAddr',
  'StatusCode',
  'HeaderMap',
  'Bytes',
  'TypeMap',
  'Infallible',
  'PhantomData',
  'Self',
  'Some',
  'None',
  'Ok',
  'Err',
  'ControlFlow',
  'Ordering',
  'Config',
  'Command',
  'Event',
  'Action',
  'Model',
  'Msg',
  'Response',
  'Body',
  'Header',
  'Headers',
  'Status',
  'Params',
  'Meta',
  'Metadata',
  'Filter',
  'Layer',
  'Service',
  'Handler',
  'Entry',
  'Record',
  'Row',
  'Key',
  'Item',
  'Node',
  'Peer',
  'Id',
  'Name',
  'Role',
  'Scope',
  'Rule',
  'Step',
  'Stage',
  'Phase',
  'Mode',
  'Kind',
  'Level',
  'Format',
  'Version',
  'Limit',
  'Timeout',
  'Retry',
  'Token',
  'Secret',
  'Tag',
  'Label',
  'Field',
  'Input',
  'Output',
  'Target',
  'Source',
  'Sink',
  'Store',
  'Cache',
  'Pool',
  'Queue',
  'Stack',
  'Map',
  'Set',
  'List',
  'Tree',
  'Graph',
  'Edge',
  'Link',
  'Index',
  'Cursor',
  'Offset',
  'Range',
  'Span',
  'Slice',
  'Chunk',
  'Frame',
  'Packet',
  'Envelope',
  'Payload',
  'Title',
  'Text',
  'Button',
  'Image',
  'File',
  'Photo',
  'Audio',
  'Video',
  'Voice',
  'Sticker',
  'Document',
  'Location',
  'Contact',
  'Poll',
  'Dice',
  'Venue',
  'Invoice',
  'Order',
  'Payment',
  'Refund',
  'Mock',
  'Cmd',
  'App',
  'Server',
  'Next',
  'Endpoint',
  'Ticket',
  'Metrics',
  'Health',
  'HealthStatus',
  'Session',
  'Admin',
  'Allow',
  'Deny',
  'Pass',
  'Handled',
  'Reply',
  'Pending',
  'Failed',
  'Delivered',
  'Active',
  'Alive',
  'Suspect',
  'Draining',
  'Dead',
  'Full',
  'Capacity',
  'Conflict',
  'Closed',
]);

// Generic std/common lowercase function calls that must NEVER be auto-linked
const BARE_LOWER_FN_DENY = new Set([
  'new',
  'default',
  'from',
  'into',
  'clone',
  'get',
  'set',
  'len',
  'is_empty',
  'ok',
  'err',
  'some',
  'none',
  'format',
  'read',
  'write',
  'send',
  'recv',
  'poll',
  'run',
  'start',
  'stop',
  'close',
  'open',
  'load',
  'save',
  'push',
  'pop',
  'insert',
  'remove',
  'delete',
  'clear',
  'reset',
  'update',
  'select',
  'map',
  'filter',
  'next',
  'first',
  'last',
  'iter',
  'collect',
  'unwrap',
  'expect',
  'sleep',
  'spawn',
  'await',
  'build',
  'finish',
  'handle',
  'call',
  'execute',
  'apply',
  'check',
  'verify',
  'parse',
  'encode',
  'decode',
  'render',
  'print',
  'log',
  'warn',
  'info',
  'debug',
  'trace',
  'error',
  'telegram',
  'discord',
  'dialog',
  'bold',
  'italic',
  'code',
  'html',
  'markdown_v2',
]);

// Router matcher single-word functions safe to link standalone specifically on `router.md`
const ROUTER_PAGE_MATCHERS = new Set([
  'text',
  'caption',
  'photo',
  'album',
  'document',
  'video',
  'voice',
  'audio',
  'animation',
  'sticker',
  'private',
  'group',
  'supergroup',
  'channel',
  'fallback',
  'unknown',
]);

const SKIP_WHOLE_SPAN_RE =
  /^(?:cargo |bun |npm |npx |git |curl |docker |just |rustup |sqlite3 |psql |redis-cli |https?:\/\/|wss?:\/\/|(?:GET|POST|PUT|PATCH|DELETE|HEAD)\s+|\/|\.\.?\/|--?[a-z]|feature\s*=|features\s*=|panic\s*=|teloxide::|dptree::|aiogram\.|grammy|telega::|class\s+|async\s+def\s+|def\s+|@router\.|bot\.|F\.|t\.me\/|#[a-z_]+\()/;

let cachedData = null;
let cachedMtime = 0;

function loadDocSymbols() {
  if (!existsSync(DOC_SYMBOLS_PATH)) return null;
  try {
    const raw = readFileSync(DOC_SYMBOLS_PATH, 'utf8');
    if (cachedData && raw.length === cachedMtime) return cachedData;
    const parsed = JSON.parse(raw);
    parsed._crateSet = new Set(parsed.crates || []);
    cachedData = parsed;
    cachedMtime = raw.length;
    return parsed;
  } catch {
    return null;
  }
}

// Generic alias names from the course manifest that are too ambiguous bare across general docs
const DOC_BARE_ALIAS_SKIP = new Set(['Unknown', 'Reject', 'Every', 'Claimed', 'OneShot']);

function priorityListForPage(slug) {
  if (slug.startsWith('discord') || slug.includes('discord') || slug.includes('serenity')) {
    return DISCORD_CRATE_PRIORITY;
  }
  if (slug === 'mcp') return ['relega-mcp', ...DEFAULT_CRATE_PRIORITY];
  if (slug === 'protocols') return ['relega-a2a', 'relega-agent', ...DEFAULT_CRATE_PRIORITY];
  if (slug === 'agents') return ['relega-agent', 'relega-mcp', 'relega-a2a', ...DEFAULT_CRATE_PRIORITY];
  if (slug === 'cluster') return ['relega-cluster', 'relega-cluster-net', ...DEFAULT_CRATE_PRIORITY];
  if (slug === 'omni-channel') return ['relega-omni', ...DEFAULT_CRATE_PRIORITY];
  if (slug === 'storage') {
    return ['relega-storage', 'relega-sqlite', 'relega-postgres', 'relega-redis', ...DEFAULT_CRATE_PRIORITY];
  }
  if (slug === 'testing') return ['relega-testing', ...DEFAULT_CRATE_PRIORITY];
  if (slug === 'esp32') return ['relega-device', 'relega-core', ...DEFAULT_CRATE_PRIORITY];
  return DEFAULT_CRATE_PRIORITY;
}

function pickCandidate(candidates, priority, requireKind = null) {
  if (!candidates || !candidates.length) return null;
  const filtered = requireKind ? candidates.filter((c) => c.kind === requireKind) : candidates;
  if (!filtered.length) return null;
  if (filtered.length === 1) return filtered[0];

  let best = filtered[0];
  let bestRank = priority.indexOf(best.crate);
  if (bestRank === -1) bestRank = 999;

  for (let i = 1; i < filtered.length; i++) {
    const rank = priority.indexOf(filtered[i].crate);
    const eff = rank === -1 ? 999 : rank;
    if (eff < bestRank) {
      best = filtered[i];
      bestRank = eff;
    }
  }
  return best;
}

function apiUrl(locale, crateName, item, mod) {
  const prefix = locale === 'ru' ? '/ru' : '';
  const base = `${SITE_BASE}${prefix}/api/#crate/${encodeURIComponent(crateName)}`;
  if (item) return `${base}/item/${encodeURIComponent(item)}`;
  if (mod) return `${base}/mod/${encodeURIComponent(mod)}`;
  return base;
}

function guideUrl(locale, docSlug) {
  const prefix = locale === 'ru' ? '/ru' : '';
  return docSlug ? `${SITE_BASE}${prefix}/docs/${docSlug}/` : `${SITE_BASE}${prefix}/docs/`;
}

function normalizeCrate(raw) {
  return raw.replace(/_/g, '-');
}

function makeResolver(data, locale, slug) {
  const priority = priorityListForPage(slug);
  const crateSet = data._crateSet;
  const isRouterPage = slug === 'router';

  function resolveDirect(token, { allowBareLowerCall = false, isCallSite = false } = {}) {
    const trimmed = token.trim();
    if (!trimmed) return null;

    // 1. Crate name (`relega`, `relega-core`, `relega-tokio`, ...)
    const asCrate = normalizeCrate(trimmed);
    if (crateSet.has(asCrate) && (trimmed.includes('-') || trimmed === 'relega')) {
      return {
        symId: `crate:${asCrate}`,
        href: apiUrl(locale, asCrate),
      };
    }

    // 2. Crate-internal structs (`InFlightBudget`, `WorkerScheduler`, `PendingTurnSet`, `FlightRecorder`)
    const intSpec = data.internals?.[trimmed];
    if (intSpec) {
      return {
        symId: trimmed,
        href: intSpec.docSlug ? guideUrl(locale, intSpec.docSlug) : apiUrl(locale, intSpec.crate),
      };
    }

    // 3. DSL suspension markers (`sleep!`, `wait_text!`)
    const dslSpec = data.dslMarkers?.[trimmed];
    if (dslSpec) {
      return {
        symId: trimmed,
        href: dslSpec.docSlug
          ? guideUrl(locale, dslSpec.docSlug)
          : apiUrl(locale, dslSpec.crate, dslSpec.apiItem),
      };
    }

    // 4. Derive / attribute macros (`#[derive(BotCommands)]`, `#[durable_dialog]`, `#[actor]`)
    if (trimmed.startsWith('#[')) {
      if (data.items[trimmed]) {
        const hit = pickCandidate(data.items[trimmed], priority);
        if (hit) {
          return {
            symId: `${hit.crate}::${trimmed}`,
            href: apiUrl(locale, hit.crate, trimmed),
          };
        }
      }
      const attrAlias = data.aliases?.[trimmed];
      if (attrAlias && data.items[attrAlias]) {
        const hit = pickCandidate(data.items[attrAlias], priority);
        if (hit) {
          return {
            symId: `${hit.crate}::${attrAlias}`,
            href: apiUrl(locale, hit.crate, attrAlias),
          };
        }
      }
      return null;
    }

    // 5. Bang macros (`dialog!`, `scene!`, `impl_scene!`, `text!`, `t!`, `t_plural!`, `durable_flow!`, `ui!`, `embed!`, `md!`, ...)
    if (trimmed.endsWith('!')) {
      const cands = data.items[trimmed];
      if (cands) {
        const hit = pickCandidate(cands, priority, 'macro');
        if (hit) {
          return {
            symId: `${hit.crate}::${trimmed}`,
            href: apiUrl(locale, hit.crate, trimmed),
          };
        }
      }
      return null;
    }

    // 6. Qualified-only manifest entries (`relega-cluster::sim::Network`, `Event::Persisted`, `Context::wait`)
    const normCrateHead = trimmed.replace(/^relega_[a-z0-9_]+/, (m) => normalizeCrate(m));
    const qSpec = data.qualifiedOnly?.[normCrateHead] ?? data.qualifiedOnly?.[trimmed];
    if (qSpec) {
      const key = normCrateHead in (data.qualifiedOnly || {}) ? normCrateHead : trimmed;
      return {
        symId: key,
        href: qSpec.item
          ? apiUrl(locale, qSpec.crate, qSpec.item)
          : apiUrl(locale, qSpec.crate, undefined, qSpec.mod),
      };
    }

    // 7. Qualified paths (`crate::...` or `Type::Member`) — must be a clean Rust path with no parens/spaces/operators
    if (trimmed.includes('::')) {
      if (!/^[A-Za-z_][A-Za-z0-9_:-]*(?:::[A-Za-z0-9_*!-]+)+$/.test(trimmed)) return null;
      const segs = trimmed.split('::');
      const head = segs[0];
      if (FOREIGN_PREFIXES.has(head)) return null;

      // 7a. Crate-prefixed path: `relega_i18n::Catalog`, `relega_axum::webhook_router`, `relega_testing::conversation`, `relega::telegram::prelude::*`
      const headCrate = normalizeCrate(head);
      if (crateSet.has(headCrate)) {
        const last = segs[segs.length - 1];
        const prev = segs.length >= 3 ? segs[segs.length - 2] : '';

        // `relega_tokio::Actors::try_tell`
        if (prev && data.items[prev]) {
          const hit = data.items[prev].find((c) => c.crate === headCrate) || pickCandidate(data.items[prev], priority);
          if (hit && hit.members?.includes(last)) {
            return {
              symId: `${hit.crate}::${prev}::${last}`,
              href: apiUrl(locale, hit.crate, prev),
            };
          }
        }

        // `relega_i18n::Catalog`, `relega_axum::webhook_router`, `relega_core::domain::Aggregate`
        if (last && last !== '*' && data.items[last]) {
          const hit =
            data.items[last].find((c) => c.crate === headCrate) ||
            (headCrate === 'relega' ? pickCandidate(data.items[last], priority) : null);
          if (hit) {
            return {
              symId: `${hit.crate}::${last}`,
              href: apiUrl(locale, hit.crate, last),
            };
          }
        }

        // Crate root / re-exported module path like `relega::telegram::extensions`
        return {
          symId: `crate:${headCrate}`,
          href: apiUrl(locale, headCrate),
        };
      }

      // 7b. `Type::Member` (2 segments: `Router::new`, `Change::Set`, `EarlyAction::Stop`, `ChatMemberTransitions::JOIN`)
      if (segs.length === 2) {
        const [typeName, memberName] = segs;
        if (!/^[A-Z]/.test(typeName)) return null;
        const cands = data.items[typeName];
        if (!cands) return null;
        // Prefer candidate that actually defines `memberName`
        const withMember = cands.filter((c) => c.members?.includes(memberName));
        if (withMember.length) {
          const hit = pickCandidate(withMember, priority);
          return {
            symId: `${hit.crate}::${typeName}::${memberName}`,
            href: apiUrl(locale, hit.crate, typeName),
          };
        }
        // Fallback: if `Type` itself is a real Relega item (not generic) and member wasn't parsed (e.g. trait impl method), link to `Type`
        if (!BARE_PASCAL_DENY.has(typeName)) {
          const hit = pickCandidate(cands, priority);
          if (hit) {
            return {
              symId: `${hit.crate}::${typeName}`,
              href: apiUrl(locale, hit.crate, typeName),
            };
          }
        }
      }
      return null;
    }

    // 8. Bare PascalCase Relega type / trait / enum (`Router`, `Plugin`, `Grant`, `WaitSlot`, `PostgresDurableHost`, ...)
    if (/^[A-Z][A-Za-z0-9_]*$/.test(trimmed)) {
      if (BARE_PASCAL_DENY.has(trimmed)) return null;
      const cands = data.items[trimmed];
      if (cands) {
        const hit = pickCandidate(cands, priority);
        if (hit) {
          return {
            symId: `${hit.crate}::${trimmed}`,
            href: apiUrl(locale, hit.crate, trimmed),
          };
        }
      }
      // Check unambiguous PascalCase variant aliases from manifest (`DropOldest`, `Coalesce`, `WriteThrough`, `ConfirmDelivered`, ...)
      const aliasTarget = !DOC_BARE_ALIAS_SKIP.has(trimmed) ? data.aliases?.[trimmed] : null;
      if (aliasTarget && aliasTarget.includes('::')) {
        return resolveDirect(aliasTarget);
      }
      return null;
    }

    // 9. Bare lowercase function (`bot_commands`, `auto_callback_answer`, `exact("ping")`, `conversation()`, ...)
    if (/^[a-z][a-z0-9_]*$/.test(trimmed)) {
      if (BARE_LOWER_FN_DENY.has(trimmed)) return null;
      const hasUnderscore = trimmed.includes('_');
      const isRouterMatcherWord = isRouterPage && ROUTER_PAGE_MATCHERS.has(trimmed);
      const allowStandalone = hasUnderscore || allowBareLowerCall || isCallSite || isRouterMatcherWord;
      if (!allowStandalone) return null;

      const cands = data.items[trimmed];
      if (cands) {
        const fnCands = cands.filter((c) => c.kind === 'fn');
        if (fnCands.length) {
          // Single-word router matchers on router.md must strictly match `relega-core::router*` (never `relega-testing::video` etc.)
          if (isRouterMatcherWord && !hasUnderscore) {
            const routerFn = fnCands.find((c) => c.crate === 'relega-core' && c.module.startsWith('router'));
            if (!routerFn) return null;
            return {
              symId: `${routerFn.crate}::${trimmed}`,
              href: apiUrl(locale, routerFn.crate, trimmed),
            };
          }
          const preferred =
            isRouterPage
              ? fnCands.find((c) => c.crate === 'relega-core' && c.module.startsWith('router')) ||
                pickCandidate(fnCands, priority)
              : pickCandidate(fnCands, priority);
          if (preferred) {
            return {
              symId: `${preferred.crate}::${trimmed}`,
              href: apiUrl(locale, preferred.crate, trimmed),
            };
          }
        }
      }

      // Check explicit method aliases for multi-word methods (`try_tell`, `admin_unquarantine`, `reconcile_unknown`, ...)
      if (hasUnderscore && data.aliases?.[trimmed]) {
        return resolveDirect(data.aliases[trimmed]);
      }
    }

    return null;
  }

  return { resolveDirect };
}

function textNode(value) {
  return { type: 'text', value };
}

function symAnchor(displayText, resolved) {
  return {
    type: 'element',
    tagName: 'a',
    properties: {
      class: 'relega-sym',
      href: resolved.href,
      'data-sym': resolved.symId,
    },
    children: [textNode(displayText)],
  };
}

function punctSpan(value) {
  return {
    type: 'element',
    tagName: 'span',
    properties: { class: 'sym-punct' },
    children: [textNode(value)],
  };
}

function extractPlainText(node) {
  if (!node) return '';
  if (node.type === 'text') return node.value || '';
  if (Array.isArray(node.children)) return node.children.map(extractPlainText).join('');
  return '';
}

function addClass(props, ...names) {
  const existing = Array.isArray(props.className)
    ? props.className
    : typeof props.className === 'string'
      ? props.className.split(/\s+/).filter(Boolean)
      : [];
  for (const n of names) {
    if (!existing.includes(n)) existing.push(n);
  }
  props.className = existing;
}

/**
 * Tokenize a raw inline `<code>` string into HAST children with Relega symbol links.
 * Returns `{ kind: 'none' | 'single' | 'compound', children }`.
 */
function transformCodeText(rawCode, resolver) {
  const trimmed = rawCode.trim();
  if (!trimmed || trimmed.length > 140) return { kind: 'none' };
  if (SKIP_WHOLE_SPAN_RE.test(trimmed)) return { kind: 'none' };

  // Fast path 1: entire span resolves directly (`Router`, `relega-core`, `#[derive(BotCommands)]`, `Change::Pass`, `bot_commands`)
  const direct = resolver.resolveDirect(trimmed);
  if (direct) {
    return {
      kind: 'single',
      children: [symAnchor(rawCode, direct)],
    };
  }

  // Fast path 2: braced enum/module group (`OverflowPolicy::{Reject, DropOldest, Coalesce}`, `relega::telegram::format::{StyledText, text!, html, markdown_v2}`)
  const braced = trimmed.match(/^([A-Za-z_][A-Za-z0-9_:]*(?:::[A-Za-z_][A-Za-z0-9_]*)*)::\{([^}]+)\}$/);
  if (braced) {
    const [, prefixPath, body] = braced;
    const isRelegaModuleGroup = /^relega(?:[-_][a-z0-9_-]+)?(?:::|$)/.test(prefixPath);
    const parentRes = !isRelegaModuleGroup ? resolver.resolveDirect(prefixPath) : resolver.resolveDirect(prefixPath.split('::')[0]);

    if (parentRes || isRelegaModuleGroup) {
      const children = [];
      let linkedAny = false;
      if (parentRes && !isRelegaModuleGroup) {
        children.push(symAnchor(prefixPath, parentRes));
        linkedAny = true;
      } else {
        children.push(textNode(prefixPath));
      }
      children.push(punctSpan('::{'));

      const parts = body.split(/(\s*,\s*)/);
      for (const part of parts) {
        const id = part.trim();
        if (!id || id === ',') {
          children.push(punctSpan(part));
          continue;
        }
        const mRes = isRelegaModuleGroup
          ? resolver.resolveDirect(id)
          : resolver.resolveDirect(`${prefixPath}::${id}`);
        if (mRes) {
          children.push(symAnchor(part, mRes));
          linkedAny = true;
        } else {
          children.push(textNode(part));
        }
      }
      children.push(punctSpan('}'));
      if (linkedAny) return { kind: 'compound', children };
    }
  }

  // Fast path 3: slash shorthand (`Aggregate::decide/evolve`)
  const slash = trimmed.match(/^([A-Za-z_][A-Za-z0-9_]*)::([A-Za-z_][A-Za-z0-9_]*)\/([A-Za-z_][A-Za-z0-9_]*)$/);
  if (slash) {
    const [, typeName, m1, m2] = slash;
    const pRes = resolver.resolveDirect(typeName);
    if (pRes) {
      const r1 = resolver.resolveDirect(`${typeName}::${m1}`);
      const r2 = resolver.resolveDirect(`${typeName}::${m2}`);
      return {
        kind: 'compound',
        children: [
          symAnchor(typeName, pRes),
          punctSpan('::'),
          r1 ? symAnchor(m1, r1) : textNode(m1),
          punctSpan('/'),
          r2 ? symAnchor(m2, r2) : textNode(m2),
        ],
      };
    }
  }

  // Guard: skip foreign crate qualified expressions (`std::...`, `tokio::...`, `Result::Err`)
  const foreignHead = trimmed.match(/^([A-Za-z_][A-Za-z0-9_]*)::/);
  if (foreignHead && FOREIGN_PREFIXES.has(foreignHead[1])) {
    return { kind: 'none' };
  }

  // General tokenizer for expressions, generics, method calls, and attributes:
  // e.g. `Grant<T>`, `Result<Change<S>, E>`, `Router::new()`, `bot_commands::<Cmd>()`,
  // `exact("ping")`, `text![]`, `#[derive(BotCommands)] #[callback(prefix = "item")]`
  const tokenRe =
    /#\[derive\([A-Za-z0-9_]+\)\]|#\[(?:durable_dialog|actor)\]|(?:relega[-_][a-z0-9_-]*(?:::[A-Za-z_][A-Za-z0-9_]*)+)|(?:relega(?:-[a-z0-9-]+)+)|(?:[A-Za-z_][A-Za-z0-9_]*::[A-Za-z_][A-Za-z0-9_]*(?:\s*\|\s*[A-Za-z_][A-Za-z0-9_]*)*)|(?:[A-Za-z_][A-Za-z0-9_]*!?)/g;

  const children = [];
  let lastIdx = 0;
  let linkedAny = false;
  let match;

  while ((match = tokenRe.exec(rawCode)) !== null) {
    const tok = match[0];
    const start = match.index;
    const end = start + tok.length;

    if (start > lastIdx) {
      children.push(textNode(rawCode.slice(lastIdx, start)));
    }

    const prevChar = start > 0 ? rawCode[start - 1] : '';
    const nextSlice = rawCode.slice(end, end + 4);
    const nextChar = nextSlice[0] || '';

    // Skip string literals, method calls on arbitrary variables (`.foo`), lifetimes, or attribute keys
    if (prevChar === '.' || prevChar === '"' || prevChar === "'" || prevChar === '/' || nextChar === '"') {
      children.push(textNode(tok));
      lastIdx = end;
      continue;
    }

    // Pattern `Change::Set | SetAndReply`
    if (tok.includes('::') && tok.includes('|')) {
      const [head, ...alts] = tok.split(/\s*\|\s*/);
      const [typeName, firstVariant] = head.split('::');
      const parentRes = resolver.resolveDirect(typeName);
      if (parentRes) {
        linkedAny = true;
        const firstRes = resolver.resolveDirect(`${typeName}::${firstVariant}`);
        children.push(symAnchor(typeName, parentRes));
        children.push(punctSpan('::'));
        children.push(firstRes ? symAnchor(firstVariant, firstRes) : textNode(firstVariant));
        for (const alt of alts) {
          const altRes = resolver.resolveDirect(`${typeName}::${alt}`);
          children.push(punctSpan(' | '));
          children.push(altRes ? symAnchor(alt, altRes) : textNode(alt));
        }
        lastIdx = end;
        continue;
      }
    }

    const isCallSite = nextSlice.startsWith('(') || nextSlice.startsWith('::<');
    const resolved = resolver.resolveDirect(tok, { isCallSite });
    if (resolved) {
      linkedAny = true;
      children.push(symAnchor(tok, resolved));
    } else {
      children.push(textNode(tok));
    }

    lastIdx = end;
  }

  if (lastIdx < rawCode.length) {
    children.push(textNode(rawCode.slice(lastIdx)));
  }

  if (!linkedAny) return { kind: 'none' };
  return { kind: 'compound', children };
}

function hasAncestorTag(node, ctx, tags) {
  let cur = node;
  while (cur) {
    const parent = ctx.parent(cur);
    if (parent?.type === 'element' && tags.has(parent.tagName)) return true;
    cur = parent;
  }
  return false;
}

function isInFirstTableColumn(node, ctx) {
  let cur = node;
  while (cur) {
    const parent = ctx.parent(cur);
    if (parent?.type === 'element' && (parent.tagName === 'td' || parent.tagName === 'th')) {
      const row = ctx.parent(parent);
      if (row?.type === 'element' && row.tagName === 'tr' && Array.isArray(row.children)) {
        const firstCell = row.children.find(
          (ch) => ch.type === 'element' && (ch.tagName === 'td' || ch.tagName === 'th'),
        );
        return firstCell === parent;
      }
      return false;
    }
    cur = parent;
  }
  return false;
}

const SKIP_ANCESTOR_TAGS = new Set(['pre', 'a', 'button', 'summary', 'script', 'style', 'svg']);

/**
 * Native Astro 7 Sätteri HAST plugin entry (`({ fileURL }) => HastVisitorInstance`).
 * Enhances inline `<code>` spans and existing `<a href="..."><code>Symbol</code></a>` links
 * across every Starlight Markdown/MDX documentation page.
 */
export function satteriRelegaSymbolsPlugin() {
  return ({ fileURL } = {}) => {
    const data = loadDocSymbols();
    if (!data) return { name: 'relega-symbols' };

    const rawPath = decodeURIComponent(
      typeof fileURL === 'string'
        ? fileURL
        : fileURL?.pathname || '',
    ).replace(/\\/g, '/');
    const locale = /\/content\/docs\/ru\//.test(rawPath) ? 'ru' : 'en';
    const baseName = path.basename(rawPath).replace(/\.(mdx?|astro)$/i, '');
    const isMigrationPage = baseName.startsWith('migration-from-');
    const resolver = makeResolver(data, locale, baseName);

    return {
      name: 'relega-symbols',
      element: [
        {
          filter: ['a'],
          visit(node, ctx) {
            if (isMigrationPage && isInFirstTableColumn(node, ctx)) return;
            const elemChildren = (node.children || []).filter((c) => c.type === 'element');
            if (elemChildren.length !== 1 || elemChildren[0].tagName !== 'code') return;
            if ((node.children || []).some((c) => c.type === 'text' && c.value.trim() !== '')) return;

            const innerText = ctx.textContent(elemChildren[0]).trim();
            const probe = innerText.replace(/<[^>]*>$/, '').replace(/\([^)]*\)$/, '');
            const resolved = resolver.resolveDirect(innerText) || resolver.resolveDirect(probe);
            if (!resolved) return;

            const prevClass = String(node.properties?.class || node.properties?.className || '').trim();
            const nextClass = [prevClass, 'relega-sym', 'relega-sym--existing'].filter(Boolean).join(' ');
            ctx.setProperty(node, 'class', nextClass);
            ctx.setProperty(node, 'data-sym', resolved.symId);
          },
        },
        {
          filter: ['code'],
          visit(node, ctx) {
            if (hasAncestorTag(node, ctx, SKIP_ANCESTOR_TAGS)) return;
            if (isMigrationPage && isInFirstTableColumn(node, ctx)) return;

            const rawCode = ctx.textContent(node);
            const result = transformCodeText(rawCode, resolver);
            if (result.kind === 'none') return;

            const prevClass = String(node.properties?.class || node.properties?.className || '').trim();
            const cls = [
              prevClass,
              'inline-code',
              result.kind === 'single' ? 'inline-code--sym' : 'inline-code--compound',
            ]
              .filter(Boolean)
              .join(' ');

            return {
              type: 'element',
              tagName: 'code',
              properties: {
                ...(node.properties || {}),
                class: cls,
              },
              children: result.children,
            };
          },
        },
      ],
    };
  };
}
