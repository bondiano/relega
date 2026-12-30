import { escapeHtml } from './rich-text';
import { GITHUB_REPO, SITE_BASE, withBase, type Locale } from './site';

interface HoverMember {
  name: string;
  sig: string;
  doc?: string;
  line?: number;
}

interface HoverEntry {
  kind:
    | 'struct'
    | 'enum'
    | 'trait'
    | 'fn'
    | 'macro'
    | 'type'
    | 'const'
    | 'variant'
    | 'method'
    | 'field'
    | 'crate'
    | 'mod'
    | 'internal';
  name: string;
  parent?: string;
  path: string;
  crate: string;
  module?: string;
  sig: string;
  parentSig?: string;
  cfg?: string;
  doc?: string;
  members?: HoverMember[];
  membersTotal?: number;
  methods?: HoverMember[];
  methodsTotal?: number;
  file?: string;
  line?: number;
  apiCrate?: string;
  apiItem?: string;
  apiMod?: string;
  docSlug?: string;
  noStd?: boolean;
  stats?: { items: number; modules: number };
}

interface HoverPayload {
  entries: Record<string, HoverEntry>;
  aliases?: Record<string, string>;
}

interface RawCrateItem {
  kind: 'struct' | 'enum' | 'trait' | 'fn' | 'type' | 'const' | 'macro';
  name: string;
  module: string;
  sig: string;
  cfg?: string;
  doc: string;
  summary: string;
  members?: HoverMember[];
  methods?: HoverMember[];
  file: string;
  line: number;
}

interface RawCrateModule {
  name: string;
  file: string;
  doc: string;
  count: number;
}

interface RawCrateJson {
  name: string;
  version: string;
  description: string;
  noStd: boolean;
  relDir: string;
  crateDoc?: string;
  modules: RawCrateModule[];
  items: RawCrateItem[];
}

const GUIDE_TITLES: Record<Locale, Record<string, string>> = {
  en: {
    architecture: 'Architecture',
    operations: 'Operations',
    storage: 'Storage',
    cluster: 'Cluster',
    flows: 'Flows',
    dialogs: 'Dialogs',
    scenes: 'Scenes',
    router: 'Router',
    client: 'Client',
    replies: 'Replies',
    'dependency-injection': 'DI & Grants',
    'telegram-guide': 'Telegram Guide',
    'bot-api-10.5': 'Bot API 10.5',
    'flood-limits': 'Flood Limits',
    transformers: 'Transformers',
    'telegram-business': 'Business',
    proxy: 'Proxy',
    scaling: 'Scaling',
    reliability: 'Reliability',
    dsl: 'DSL',
    testing: 'Testing',
    agents: 'AI Agents',
    mcp: 'MCP',
    protocols: 'AG-UI & A2A',
    otel: 'Telemetry',
    'omni-channel': 'Omni-Channel',
    'discord-guide': 'Discord',
    'discord-dsl': 'Discord DSL',
    esp32: 'ESP32',
    'portable-agents': 'Portable Agents',
  },
  ru: {
    architecture: 'Архитектура',
    operations: 'Эксплуатация',
    storage: 'Хранилища',
    cluster: 'Кластер',
    flows: 'Потоки',
    dialogs: 'Диалоги',
    scenes: 'Сцены',
    router: 'Роутер',
    client: 'Клиент',
    replies: 'Ответы',
    'dependency-injection': 'DI и права',
    'telegram-guide': 'Telegram',
    'bot-api-10.5': 'Bot API 10.5',
    'flood-limits': 'Лимиты',
    transformers: 'Трансформеры',
    'telegram-business': 'Business',
    proxy: 'Прокси',
    scaling: 'Масштабирование',
    reliability: 'Надёжность',
    dsl: 'DSL',
    testing: 'Тестирование',
    agents: 'AI-агенты',
    mcp: 'MCP',
    protocols: 'AG-UI и A2A',
    otel: 'Телеметрия',
    'omni-channel': 'Омниканальность',
    'discord-guide': 'Discord',
    'discord-dsl': 'Discord DSL',
    esp32: 'ESP32',
    'portable-agents': 'Переносимость',
  },
};

function inferGuideSlug(crateName: string, moduleName?: string, itemName?: string): string | undefined {
  const mod = moduleName || '';
  if (crateName === 'relega-core') {
    if (mod.startsWith('router')) return 'router';
    if (mod.startsWith('scene')) return 'scenes';
    if (mod.startsWith('format') || mod.startsWith('text')) return 'replies';
    if (mod.startsWith('scope') || mod.startsWith('di') || itemName === 'Grant' || itemName === 'Provides' || itemName === 'Res') {
      return 'dependency-injection';
    }
    if (mod.startsWith('wait') || mod.startsWith('middleware')) return 'operations';
    return 'architecture';
  }
  if (crateName === 'relega-flow') {
    if (mod.includes('dialog')) return 'dialogs';
    return 'flows';
  }
  if (crateName === 'relega-tokio') {
    if (mod.includes('queue') || mod.includes('rate')) return 'flood-limits';
    if (mod.includes('durable')) return 'storage';
    if (mod.includes('polling') || mod.includes('webhook')) return 'telegram-guide';
    return 'operations';
  }
  if (crateName === 'relega-agent') {
    if (mod.includes('agui')) return 'protocols';
    return 'agents';
  }
  const byCrate: Record<string, string> = {
    'relega-storage': 'storage',
    'relega-sqlite': 'storage',
    'relega-postgres': 'storage',
    'relega-redis': 'storage',
    'relega-cluster': 'cluster',
    'relega-cluster-net': 'cluster',
    'relega-cluster-telegram': 'cluster',
    'relega-cluster-discord': 'cluster',
    'relega-macros': 'dsl',
    'relega-i18n': 'dsl',
    'relega-testing': 'testing',
    'relega-observer': 'operations',
    'relega-inspect': 'operations',
    'relega-inspect-wire': 'operations',
    'relega-mcp': 'mcp',
    'relega-a2a': 'protocols',
    'relega-otel': 'otel',
    'relega-omni': 'omni-channel',
    'relega-device': 'esp32',
    'relega-axum': 'operations',
    'relega-telegram-client': 'client',
    'relega-telegram-http': 'client',
    'relega-telegram-reqwest': 'client',
    'relega-telegram-ureq': 'client',
    'relega-telegram-types': 'bot-api-10.5',
    'relega-telegram-webapp': 'telegram-guide',
    'relega-discord': 'discord-guide',
    'relega-discord-client': 'discord-guide',
    'relega-discord-gateway': 'discord-guide',
    'relega-discord-http': 'discord-guide',
    'relega-discord-types': 'discord-guide',
    'relega-discord-cache': 'discord-guide',
    'relega-discord-ratelimit': 'discord-guide',
    'relega-discord-reqwest': 'discord-guide',
    'relega-discord-ureq': 'discord-guide',
    'relega-discord-voice': 'discord-guide',
    'relega-discord-activities': 'discord-guide',
  };
  return byCrate[crateName];
}

const COPY = {
  en: {
    loading: 'Loading symbol signature…',
    variants: 'Variants',
    fields: 'Fields',
    traitItems: 'Trait items',
    methods: 'Key methods',
    moreInApi: (n: number) => `+${n} more in API docs`,
    apiDocs: 'API Docs',
    guidePrefix: 'Guide:',
    source: 'Source',
    internalNote: 'Crate-internal runtime component (pub(crate))',
    inParent: 'in',
    crateStats: (items: number, mods: number) => `${items} public items · ${mods} modules`,
    close: 'Close hover',
    kindLabels: {
      struct: 'struct',
      enum: 'enum',
      trait: 'trait',
      fn: 'fn',
      macro: 'macro',
      type: 'type',
      const: 'const',
      variant: 'variant',
      method: 'method',
      field: 'field',
      crate: 'crate',
      mod: 'mod',
      internal: 'internal',
    } as Record<HoverEntry['kind'], string>,
  },
  ru: {
    loading: 'Загрузка сигнатуры символа…',
    variants: 'Варианты',
    fields: 'Поля',
    traitItems: 'Элементы трейта',
    methods: 'Основные методы',
    moreInApi: (n: number) => `ещё +${n} в справочнике API`,
    apiDocs: 'Открыть API',
    guidePrefix: 'Глава:',
    source: 'Исходник',
    internalNote: 'Внутренний компонент рантайма (pub(crate))',
    inParent: 'внутри',
    crateStats: (items: number, mods: number) => `${items} публичных элементов · ${mods} модулей`,
    close: 'Закрыть справку',
    kindLabels: {
      struct: 'struct',
      enum: 'enum',
      trait: 'trait',
      fn: 'fn',
      macro: 'macro',
      type: 'type',
      const: 'const',
      variant: 'variant',
      method: 'method',
      field: 'field',
      crate: 'crate',
      mod: 'mod',
      internal: 'internal',
    } as Record<HoverEntry['kind'], string>,
  },
};

/* ── Lightweight Deterministic Rust Syntax Highlighter (matches relegaDarkTheme) ── */
const RUST_KEYWORDS = new Set([
  'as', 'async', 'await', 'break', 'const', 'continue', 'crate', 'dyn', 'else',
  'enum', 'extern', 'fn', 'for', 'if', 'impl', 'in', 'let', 'loop', 'match',
  'mod', 'move', 'mut', 'pub', 'ref', 'return', 'self', 'static', 'struct',
  'super', 'trait', 'type', 'unsafe', 'use', 'where', 'while', 'macro_rules',
]);

const RUST_PRIMITIVES = new Set([
  'bool', 'char', 'str', 'u8', 'u16', 'u32', 'u64', 'u128', 'usize',
  'i8', 'i16', 'i32', 'i64', 'i128', 'isize', 'f32', 'f64', 'Self',
  'Option', 'Result', 'Vec', 'String', 'Box', 'Arc', 'Rc', 'Pin', 'Future',
  'Send', 'Sync', 'Clone', 'Copy', 'Debug', 'Default', 'Eq', 'PartialEq',
  'Ord', 'PartialOrd', 'Hash', 'Display', 'Error', 'Iterator', 'From', 'Into',
]);

const RUST_CONSTANTS = new Set(['true', 'false', 'Some', 'None', 'Ok', 'Err']);

const RUST_TOKEN_RE =
  /(\/\/[^\n]*|"[^"\\]*(?:\\.[^"\\]*)*"|#!?\[[^\]]*\]|'[a-zA-Z_][a-zA-Z0-9_]*\b|\b0x[0-9a-fA-F_]+\b|\b\d[\d_]*(?:\.\d[\d_]*)?(?:[ui](?:8|16|32|64|128|size)|f(?:32|64))?\b|\b[a-zA-Z_][a-zA-Z0-9_]*!|\b[a-zA-Z_][a-zA-Z0-9_]*\b)/g;

function highlightRustSig(code: string): string {
  let out = '';
  let lastIdx = 0;
  let match: RegExpExecArray | null;
  RUST_TOKEN_RE.lastIndex = 0;

  while ((match = RUST_TOKEN_RE.exec(code)) !== null) {
    if (match.index > lastIdx) {
      out += escapeHtml(code.slice(lastIdx, match.index));
    }
    const tok = match[0];
    const safe = escapeHtml(tok);

    if (tok.startsWith('//')) {
      out += `<span class="rs-com">${safe}</span>`;
    } else if (tok.startsWith('"')) {
      out += `<span class="rs-str">${safe}</span>`;
    } else if (tok.startsWith('#[')) {
      out += `<span class="rs-attr">${safe}</span>`;
    } else if (tok.startsWith("'")) {
      out += `<span class="rs-life">${safe}</span>`;
    } else if (/^\d/.test(tok)) {
      out += `<span class="rs-num">${safe}</span>`;
    } else if (tok.endsWith('!')) {
      out += `<span class="rs-mac">${safe}</span>`;
    } else if (RUST_KEYWORDS.has(tok)) {
      out += `<span class="rs-kw">${safe}</span>`;
    } else if (RUST_CONSTANTS.has(tok)) {
      out += `<span class="rs-num">${safe}</span>`;
    } else if (RUST_PRIMITIVES.has(tok) || /^[A-Z][A-Za-z0-9_]*$/.test(tok)) {
      out += `<span class="rs-ty">${safe}</span>`;
    } else {
      const nextSlice = code.slice(match.index + tok.length, match.index + tok.length + 4);
      if (nextSlice.startsWith('(') || nextSlice.startsWith('::<') || nextSlice.startsWith('<')) {
        out += `<span class="rs-fn">${safe}</span>`;
      } else {
        out += safe;
      }
    }
    lastIdx = match.index + tok.length;
  }

  if (lastIdx < code.length) {
    out += escapeHtml(code.slice(lastIdx));
  }
  return out;
}

function trimHoverDoc(doc: string): string {
  if (!doc) return '';
  const lines = doc.split('\n');
  const out: string[] = [];
  let len = 0;
  let inCode = false;
  for (const raw of lines) {
    const t = raw.trim();
    if (t.startsWith('```')) {
      if (out.length > 0) break;
      inCode = !inCode;
      continue;
    }
    if (inCode) continue;
    if (/^#{1,3}\s+/.test(t) && out.length > 0) break;
    if (!t) {
      if (out.length > 0 && out[out.length - 1] !== '') out.push('');
      if (len > 260) break;
      continue;
    }
    out.push(t);
    len += t.length;
    if (len > 520) break;
  }
  while (out.length && out[out.length - 1] === '') out.pop();
  return out.join('\n').trim();
}

function renderHoverInlineDoc(md: string): string {
  const escaped = escapeHtml(md);
  return escaped
    .replace(/\[`([^`]+)`\]\([^)]+\)/g, '<code class="lsp-inline">$1</code>')
    .replace(/\[`([^`]+)`\]/g, '<code class="lsp-inline">$1</code>')
    .replace(/\[([^\]]+)\]\((https?:\/\/[^)]+)\)/g, '<a href="$2" target="_blank" rel="noopener noreferrer">$1</a>')
    .replace(/\[([^\]]+)\]\([^)]+\)/g, '$1')
    .replace(/`([^`]+)`/g, '<code class="lsp-inline">$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');
}

function renderHoverMarkdown(md: string): string {
  if (!md || !md.trim()) return '';
  const blocks = md.replace(/\r\n/g, '\n').split(/\n{2,}/);
  return blocks
    .map((block) => {
      const lines = block
        .split('\n')
        .map((l) => l.trim())
        .filter(Boolean);
      if (!lines.length) return '';
      if (lines.every((l) => /^[-*]\s+/.test(l))) {
        return `<ul>${lines.map((l) => `<li>${renderHoverInlineDoc(l.replace(/^[-*]\s+/, ''))}</li>`).join('')}</ul>`;
      }
      return `<p>${renderHoverInlineDoc(lines.join(' '))}</p>`;
    })
    .join('');
}

let mounted = false;
let payloadPromise: Promise<HoverPayload | null> | null = null;
const crateJsonCache = new Map<string, Promise<RawCrateJson | null>>();
const resolvedEntryCache = new Map<string, HoverEntry | null>();

function loadHoverPayload(): Promise<HoverPayload | null> {
  if (!payloadPromise) {
    payloadPromise = fetch(`${SITE_BASE}/api-data/lsp-hover.json`)
      .then((res) => (res.ok ? (res.json() as Promise<HoverPayload>) : null))
      .catch(() => null);
  }
  return payloadPromise;
}

function loadCrateJson(crateName: string): Promise<RawCrateJson | null> {
  let promise = crateJsonCache.get(crateName);
  if (!promise) {
    promise = fetch(`${SITE_BASE}/api-data/crates/${encodeURIComponent(crateName)}.json`)
      .then((res) => (res.ok ? (res.json() as Promise<RawCrateJson>) : null))
      .catch(() => null);
    crateJsonCache.set(crateName, promise);
  }
  return promise;
}

function buildEntryFromCrate(
  crateData: RawCrateJson,
  itemName: string,
  memberName?: string,
): HoverEntry | null {
  const rustCrate = crateData.name.replace(/-/g, '_');

  // Module target: `mod:<modName>`
  if (itemName.startsWith('mod:')) {
    const modName = itemName.slice(4);
    const modInfo = crateData.modules.find((m) => m.name === modName);
    return {
      kind: 'mod',
      name: modName,
      path: `${rustCrate}::${modName}`,
      crate: crateData.name,
      module: modName,
      sig: `pub mod ${modName}`,
      doc: trimHoverDoc(modInfo?.doc || crateData.description),
      file: modInfo?.file || `${crateData.relDir}/src/lib.rs`,
      line: 1,
      apiCrate: crateData.name,
      apiMod: modName,
      docSlug: inferGuideSlug(crateData.name, modName),
    };
  }

  const it = crateData.items.find((x) => x.name === itemName);
  if (!it) return null;

  const modPath = it.module === 'root' ? '' : `::${it.module}`;
  const fullPath = `${rustCrate}${modPath}::${it.name}`;
  const docSlug = inferGuideSlug(crateData.name, it.module === 'root' ? '' : it.module, it.name);

  if (memberName) {
    const member = (it.members || []).find((m) => m.name === memberName);
    const method = !member ? (it.methods || []).find((m) => m.name === memberName) : undefined;
    const target = member ?? method;
    if (target) {
      const isConst = Boolean(method && /^pub\s+const\s+/.test(target.sig));
      const mKind: HoverEntry['kind'] = member
        ? it.kind === 'enum'
          ? 'variant'
          : it.kind === 'trait'
            ? 'method'
            : 'field'
        : isConst
          ? 'const'
          : 'method';
      return {
        kind: mKind,
        name: target.name,
        parent: it.name,
        path: `${fullPath}::${target.name}`,
        crate: crateData.name,
        module: it.module === 'root' ? '' : it.module,
        sig:
          mKind === 'variant'
            ? `${it.name}::${target.sig}`
            : mKind === 'field'
              ? `pub ${target.sig}`
              : target.sig,
        parentSig: it.sig,
        doc: target.doc || trimHoverDoc(it.summary || it.doc),
        file: it.file,
        line: target.line || it.line,
        apiCrate: crateData.name,
        apiItem: it.name,
        docSlug,
      };
    }
  }

  const membersPreview = (it.members || []).slice(0, 6);
  const methodsPreview = !membersPreview.length ? (it.methods || []).slice(0, 5) : [];

  return {
    kind: it.kind,
    name: it.name,
    path: fullPath,
    crate: crateData.name,
    module: it.module === 'root' ? '' : it.module,
    sig: it.sig,
    cfg: it.cfg,
    doc: trimHoverDoc(it.doc || it.summary),
    members: membersPreview.length ? membersPreview : undefined,
    membersTotal: it.members?.length,
    methods: methodsPreview.length ? methodsPreview : undefined,
    methodsTotal: it.methods?.length,
    file: it.file,
    line: it.line,
    apiCrate: crateData.name,
    apiItem: it.name,
    docSlug,
  };
}

async function resolveEntry(symId: string): Promise<HoverEntry | null> {
  if (resolvedEntryCache.has(symId)) {
    return resolvedEntryCache.get(symId) ?? null;
  }

  // 1. Direct crate-scoped doc symbol (`relega-core::Router` or `relega-core::Router::layer` or `relega-macros::#[derive(BotCommands)]`)
  const crateMatch = symId.match(/^(relega(?:-[a-z0-9-]+)?)::(.+)$/);
  if (crateMatch) {
    const [, crateName, rest] = crateMatch;
    // Check prebuilt lsp-hover.json first if it explicitly carries this key (e.g. `relega-cluster::sim::Network`)
    const payload = await loadHoverPayload();
    if (payload?.entries[symId]) {
      resolvedEntryCache.set(symId, payload.entries[symId]);
      return payload.entries[symId];
    }

    const sepIdx = rest.indexOf('::');
    const itemName = sepIdx === -1 ? rest : rest.slice(0, sepIdx);
    const memberName = sepIdx === -1 ? undefined : rest.slice(sepIdx + 2);
    const crateData = await loadCrateJson(crateName);
    const entry = crateData ? buildEntryFromCrate(crateData, itemName, memberName) : null;
    resolvedEntryCache.set(symId, entry);
    return entry;
  }

  // 2. Prebuilt course/crate/internal/DSL hover index
  const payload = await loadHoverPayload();
  if (payload) {
    const direct = payload.entries[symId];
    if (direct) {
      resolvedEntryCache.set(symId, direct);
      return direct;
    }
    const aliased = payload.aliases?.[symId];
    if (aliased && payload.entries[aliased]) {
      resolvedEntryCache.set(symId, payload.entries[aliased]);
      return payload.entries[aliased];
    }
  }

  resolvedEntryCache.set(symId, null);
  return null;
}

function buildApiLink(locale: Locale, entry: HoverEntry): string | null {
  if (!entry.apiCrate) return null;
  const prefix = locale === 'ru' ? '/ru' : '';
  const base = withBase(`${prefix}/api/#crate/${encodeURIComponent(entry.apiCrate)}`);
  if (entry.apiItem) return `${base}/item/${encodeURIComponent(entry.apiItem)}`;
  if (entry.apiMod) return `${base}/mod/${encodeURIComponent(entry.apiMod)}`;
  return base;
}

function buildGuideLink(locale: Locale, docSlug?: string): { href: string; label: string } | null {
  if (!docSlug) return null;
  const prefix = locale === 'ru' ? '/ru' : '';
  const href = withBase(`${prefix}/docs/${docSlug}/`);
  // Don't show a redundant "Guide: X" pill when the reader is already on that exact guide page
  const current = window.location.pathname.replace(/\/+$/, '');
  const target = href.replace(/\/+$/, '');
  if (current === target) return null;
  const title = GUIDE_TITLES[locale][docSlug] ?? docSlug;
  return {
    href,
    label: `${COPY[locale].guidePrefix} ${title}`,
  };
}

function prefetchPageSymbols() {
  const syms = document.querySelectorAll<HTMLElement>('[data-sym]');
  if (!syms.length) return;
  let needsHoverPayload = false;
  const crateCounts = new Map<string, number>();

  syms.forEach((el) => {
    const id = el.dataset.sym;
    if (!id) return;
    const m = id.match(/^(relega(?:-[a-z0-9-]+)?)::/);
    if (m) {
      crateCounts.set(m[1], (crateCounts.get(m[1]) || 0) + 1);
    } else {
      needsHoverPayload = true;
    }
  });

  if (needsHoverPayload) {
    void loadHoverPayload();
  }

  // Prefetch the top 3 most referenced crates on the current page so first hover is instant
  const topCrates = [...crateCounts.entries()]
    .sort((a, b) => b[1] - a[1])
    .slice(0, 3)
    .map(([name]) => name);
  for (const name of topCrates) {
    void loadCrateJson(name);
  }
}

export function mountLspHover(locale: Locale): void {
  if (mounted || typeof document === 'undefined') return;
  mounted = true;

  const t = COPY[locale];

  if ('requestIdleCallback' in window) {
    (window as Window & { requestIdleCallback: (cb: () => void, opts?: { timeout: number }) => number })
      .requestIdleCallback(() => prefetchPageSymbols(), { timeout: 1500 });
  } else {
    window.setTimeout(() => prefetchPageSymbols(), 600);
  }

  const card = document.createElement('div');
  card.className = 'lsp-hover-card';
  card.setAttribute('role', 'tooltip');
  card.setAttribute('aria-hidden', 'true');
  card.hidden = true;
  document.body.appendChild(card);

  let activeAnchor: HTMLElement | null = null;
  let openTimer: number | null = null;
  let closeTimer: number | null = null;
  let openScrollY = 0;
  let requestSeq = 0;

  function clearTimers() {
    if (openTimer !== null) {
      window.clearTimeout(openTimer);
      openTimer = null;
    }
    if (closeTimer !== null) {
      window.clearTimeout(closeTimer);
      closeTimer = null;
    }
  }

  function hideCard() {
    clearTimers();
    if (activeAnchor) {
      activeAnchor.classList.remove('is-lsp-active');
    }
    activeAnchor = null;
    card.classList.remove('is-visible');
    card.setAttribute('aria-hidden', 'true');
    card.hidden = true;
  }

  function positionCard(anchor: HTMLElement) {
    const rect = anchor.getBoundingClientRect();
    const vw = window.innerWidth;
    const vh = window.innerHeight;
    const margin = 12;
    const gap = 8;

    const cardRect = card.getBoundingClientRect();
    const cardW = cardRect.width || Math.min(492, vw - margin * 2);
    const cardH = cardRect.height || 220;

    const spaceBelow = vh - rect.bottom - margin;
    const spaceAbove = rect.top - margin;

    let top: number;
    let placement: 'bottom' | 'top';
    if (spaceBelow >= cardH + gap || spaceBelow >= spaceAbove) {
      placement = 'bottom';
      top = Math.min(vh - cardH - margin, rect.bottom + gap);
    } else {
      placement = 'top';
      top = Math.max(margin, rect.top - cardH - gap);
    }

    let left = rect.left;
    if (left + cardW > vw - margin) {
      left = vw - cardW - margin;
    }
    if (left < margin) {
      left = margin;
    }

    card.dataset.placement = placement;
    card.style.left = `${Math.round(left)}px`;
    card.style.top = `${Math.round(top)}px`;
  }

  function renderEntryHtml(entry: HoverEntry): string {
    const kindLabel = t.kindLabels[entry.kind] ?? entry.kind;
    const apiHref = buildApiLink(locale, entry);
    const guide = buildGuideLink(locale, entry.docSlug);
    const ghHref = entry.file
      ? `${GITHUB_REPO}/blob/main/${entry.file}${entry.line && entry.line > 1 ? `#L${entry.line}` : ''}`
      : null;

    const parentSigHtml = entry.parentSig
      ? `<div class="lsp-parent-sig"><span class="rs-com">// ${escapeHtml(t.inParent)} </span>${highlightRustSig(entry.parentSig)}</div>`
      : '';

    const docHtml = entry.doc ? `<div class="lsp-doc">${renderHoverMarkdown(entry.doc)}</div>` : '';

    const internalNoteHtml =
      entry.kind === 'internal'
        ? `<div class="lsp-meta-note">${escapeHtml(t.internalNote)}</div>`
        : '';

    const statsHtml = entry.stats
      ? `<div class="lsp-meta-note">${escapeHtml(t.crateStats(entry.stats.items, entry.stats.modules))}</div>`
      : '';

    const cfgHtml = entry.cfg
      ? `<span class="lsp-cfg-pill">cfg(${escapeHtml(entry.cfg)})</span>`
      : '';

    const noStdHtml = entry.noStd
      ? `<span class="lsp-nostd-pill">#![no_std]</span>`
      : '';

    const memberItems = entry.members?.length ? entry.members : entry.methods;
    const memberTotal = entry.members?.length ? entry.membersTotal : entry.methodsTotal;
    let membersHtml = '';
    if (memberItems && memberItems.length > 0) {
      const heading =
        entry.kind === 'enum'
          ? t.variants
          : entry.kind === 'trait'
            ? t.traitItems
            : entry.members?.length
              ? t.fields
              : t.methods;
      const moreCount = memberTotal && memberTotal > memberItems.length ? memberTotal - memberItems.length : 0;
      membersHtml = `
        <div class="lsp-members">
          <div class="lsp-members-head">${escapeHtml(heading)}</div>
          <ul class="lsp-members-list">
            ${memberItems
              .map(
                (m) => `<li>
                  <code class="lsp-member-sig">${highlightRustSig(m.sig)}</code>
                  ${m.doc ? `<span class="lsp-member-doc">${renderHoverInlineDoc(m.doc)}</span>` : ''}
                </li>`,
              )
              .join('')}
          </ul>
          ${moreCount > 0 ? `<div class="lsp-members-more">${escapeHtml(t.moreInApi(moreCount))}</div>` : ''}
        </div>
      `;
    }

    const srcLabel = entry.file
      ? `${entry.file.replace(/^crates\//, '')}${entry.line && entry.line > 1 ? `:${entry.line}` : ''}`
      : t.source;

    return `
      <div class="lsp-head">
        <div class="lsp-head-left">
          <span class="lsp-kind lsp-kind--${escapeHtml(entry.kind)}">${escapeHtml(kindLabel)}</span>
          <span class="lsp-path" title="${escapeHtml(entry.path)}">${escapeHtml(entry.path)}</span>
          ${noStdHtml}
          ${cfgHtml}
        </div>
        <button type="button" class="lsp-close-btn" aria-label="${escapeHtml(t.close)}">×</button>
      </div>
      <div class="lsp-sig-plate">
        <pre><code>${highlightRustSig(entry.sig)}</code></pre>
        ${parentSigHtml}
      </div>
      <div class="lsp-body">
        ${docHtml}
        ${internalNoteHtml}
        ${statsHtml}
        ${membersHtml}
      </div>
      <div class="lsp-foot">
        <div class="lsp-foot-links">
          ${apiHref ? `<a class="lsp-foot-link lsp-foot-link--primary" href="${escapeHtml(apiHref)}">${escapeHtml(t.apiDocs)} →</a>` : ''}
          ${guide ? `<a class="lsp-foot-link" href="${escapeHtml(guide.href)}">${escapeHtml(guide.label)} →</a>` : ''}
        </div>
        ${ghHref ? `<a class="lsp-src-link" href="${escapeHtml(ghHref)}" target="_blank" rel="noopener noreferrer">${escapeHtml(srcLabel)}</a>` : ''}
      </div>
    `;
  }

  async function showForAnchor(anchor: HTMLElement) {
    const symId = anchor.dataset.sym;
    if (!symId) return;
    const seq = ++requestSeq;

    if (activeAnchor && activeAnchor !== anchor) {
      activeAnchor.classList.remove('is-lsp-active');
    }
    activeAnchor = anchor;
    activeAnchor.classList.add('is-lsp-active');
    openScrollY = window.scrollY;

    const entry = await resolveEntry(symId);
    if (seq !== requestSeq || activeAnchor !== anchor) return;
    if (!entry) {
      hideCard();
      return;
    }

    card.innerHTML = renderEntryHtml(entry);
    card.hidden = false;
    card.setAttribute('aria-hidden', 'false');
    positionCard(anchor);

    requestAnimationFrame(() => {
      if (seq === requestSeq && !card.hidden) {
        card.classList.add('is-visible');
      }
    });
  }

  function scheduleOpen(anchor: HTMLElement, immediate = false) {
    clearTimers();
    const symId = anchor.dataset.sym;
    if (!symId) return;
    if (activeAnchor === anchor && !card.hidden) return;
    const delay = immediate || !card.hidden ? 25 : 140;
    openTimer = window.setTimeout(() => {
      void showForAnchor(anchor);
    }, delay);
  }

  function scheduleClose() {
    if (openTimer !== null) {
      window.clearTimeout(openTimer);
      openTimer = null;
    }
    if (closeTimer !== null) window.clearTimeout(closeTimer);
    closeTimer = window.setTimeout(() => {
      hideCard();
    }, 200);
  }

  document.addEventListener('mouseover', (ev) => {
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;
    if (card.contains(target)) {
      if (closeTimer !== null) {
        window.clearTimeout(closeTimer);
        closeTimer = null;
      }
      return;
    }
    const sym = target.closest<HTMLElement>('.relega-sym[data-sym]');
    if (sym) {
      scheduleOpen(sym);
    }
  });

  document.addEventListener('mouseout', (ev) => {
    const target = ev.target instanceof Element ? ev.target : null;
    const related = ev.relatedTarget instanceof Element ? ev.relatedTarget : null;
    if (!target) return;

    const leavingSym = target.closest<HTMLElement>('.relega-sym[data-sym]');
    const leavingCard = card.contains(target);
    if (!leavingSym && !leavingCard) return;

    if (related && (card.contains(related) || related.closest('.relega-sym[data-sym]'))) {
      return;
    }
    scheduleClose();
  });

  document.addEventListener('focusin', (ev) => {
    const target = ev.target instanceof Element ? ev.target : null;
    if (!target) return;
    if (card.contains(target)) {
      clearTimers();
      return;
    }
    const sym = target.closest<HTMLElement>('.relega-sym[data-sym]');
    if (sym) {
      scheduleOpen(sym, true);
    } else if (!card.hidden) {
      hideCard();
    }
  });

  document.addEventListener('focusout', (ev) => {
    const related = ev.relatedTarget instanceof Element ? ev.relatedTarget : null;
    if (!card.hidden && (!related || (!card.contains(related) && !related.closest('.relega-sym[data-sym]')))) {
      scheduleClose();
    }
  });

  card.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest('.lsp-close-btn') : null;
    if (btn) {
      hideCard();
    }
  });

  document.addEventListener('keydown', (ev) => {
    if (ev.key === 'Escape' && !card.hidden) {
      const prev = activeAnchor;
      hideCard();
      prev?.focus({ preventScroll: true });
    }
  });

  window.addEventListener(
    'scroll',
    () => {
      if (card.hidden || !activeAnchor) return;
      if (Math.abs(window.scrollY - openScrollY) > 36) {
        hideCard();
      } else {
        positionCard(activeAnchor);
      }
    },
    { passive: true },
  );

  window.addEventListener(
    'resize',
    () => {
      if (!card.hidden && activeAnchor) {
        positionCard(activeAnchor);
      }
    },
    { passive: true },
  );

  document.addEventListener('pointerdown', (ev) => {
    if (card.hidden) return;
    const target = ev.target instanceof Element ? ev.target : null;
    if (target && (card.contains(target) || target.closest('.relega-sym[data-sym]'))) return;
    hideCard();
  });
}
