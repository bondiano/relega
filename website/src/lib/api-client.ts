import { GITHUB_REPO, SITE_BASE, syncLocaleHashLinks, type Locale } from './site';
import { escapeHtml, formatRichText } from './rich-text';

interface LayerGroup {
  id: string;
  layer: 'core' | 'channels' | 'runtime' | 'storage' | 'cluster';
  labelEn: string;
  labelRu: string;
}

type ItemKind = 'struct' | 'enum' | 'trait' | 'fn' | 'type' | 'const' | 'macro';

interface CrateSummary {
  name: string;
  version: string;
  description: string;
  groupId: string;
  layer: LayerGroup['layer'];
  noStd: boolean;
  relDir: string;
  featuresCount: number;
  counts: Record<ItemKind, number>;
  totalItems: number;
  moduleCount: number;
}

interface MemberEntry {
  name: string;
  sig: string;
  doc: string;
  line?: number;
}

interface ApiItem {
  kind: ItemKind;
  name: string;
  module: string;
  sig: string;
  cfg?: string;
  doc: string;
  summary: string;
  members?: MemberEntry[];
  methods?: MemberEntry[];
  file: string;
  line: number;
}

interface CrateModule {
  name: string;
  file: string;
  doc: string;
  count: number;
}

interface CrateReexport {
  sig: string;
  cfg?: string;
  line: number;
}

interface CrateDetail {
  name: string;
  version: string;
  description: string;
  groupId: string;
  layer: LayerGroup['layer'];
  noStd: boolean;
  relDir: string;
  features: string[];
  workspaceDeps: string[];
  crateDoc: string;
  reexports: CrateReexport[];
  modules: CrateModule[];
  counts: Record<ItemKind, number>;
  items: ApiItem[];
}

// Tuple emitted by build-api-data.mjs: [crateIndex, kindCode, name, module, summary]
type SearchTuple = [number, string, string, string, string];

interface MasterIndex {
  generatedAt: string;
  totalCrates: number;
  totalItems: number;
  groups: LayerGroup[];
  crates: CrateSummary[];
  search: SearchTuple[];
}

const CODE_TO_KIND: Record<string, ItemKind> = {
  s: 'struct',
  e: 'enum',
  t: 'trait',
  f: 'fn',
  y: 'type',
  c: 'const',
  m: 'macro',
};

const KIND_ORDER: ItemKind[] = ['struct', 'enum', 'trait', 'fn', 'macro', 'type', 'const'];

const PAGE_BATCH = 80;

const COPY = {
  en: {
    crates: 'crates',
    items: 'items',
    modules: 'modules',
    allCrates: 'All crates',
    crateSwitcher: 'Switch crate',
    prevCrate: 'Previous crate',
    nextCrate: 'Next crate',
    globalPlaceholder: (n: number) => `Search all ${n} crates & symbols…`,
    filterCrates: 'Filter crates…',
    filterItems: 'Filter symbols in',
    kindFilter: 'Filter by symbol kind',
    allKinds: 'All',
    allModules: 'All modules',
    kindLabels: {
      struct: 'Struct',
      enum: 'Enum',
      trait: 'Trait',
      fn: 'Fn',
      macro: 'Macro',
      type: 'Type',
      const: 'Const',
    } as Record<ItemKind, string>,
    copy: 'Copy',
    copied: 'Copied',
    source: 'Source',
    workspaceDeps: 'Workspace dependencies',
    features: 'Cargo features',
    overview: 'Crate documentation',
    reexports: 'Public re-exports',
    fields: 'Fields',
    variants: 'Variants',
    traitMembers: 'Trait items',
    methods: 'Inherent methods',
    noItems: 'No public items match the current filter.',
    resetFilters: 'Reset filters',
    noSearchMatches: 'No matching crates or symbols across the workspace.',
    showMore: 'Show more',
    showAll: 'Show all',
    showing: 'Showing',
    of: 'of',
    loadError: 'Could not load workspace API index. Run `bun run build-api-data` first.',
    crateLoadError: 'Could not load crate specification.',
    openMenu: 'Crates',
    closeMenu: 'Close',
    rootMod: 'root',
    noStdTitle: 'Supports #![no_std] environments',
    crateResult: 'crate',
    jumpHint: 'Enter to open · Esc to close',
  },
  ru: {
    crates: 'крейтов',
    items: 'элементов',
    modules: 'модулей',
    allCrates: 'Все крейты',
    crateSwitcher: 'Выбор крейта',
    prevCrate: 'Предыдущий крейт',
    nextCrate: 'Следующий крейт',
    globalPlaceholder: (n: number) => `Поиск по всем ${n} крейтам и символам…`,
    filterCrates: 'Фильтр крейтов…',
    filterItems: 'Фильтр символов в',
    kindFilter: 'Фильтр по виду символа',
    allKinds: 'Все',
    allModules: 'Все модули',
    kindLabels: {
      struct: 'Struct',
      enum: 'Enum',
      trait: 'Trait',
      fn: 'Fn',
      macro: 'Macro',
      type: 'Type',
      const: 'Const',
    } as Record<ItemKind, string>,
    copy: 'Копировать',
    copied: 'Скопировано',
    source: 'Исходник',
    workspaceDeps: 'Зависимости в workspace',
    features: 'Флаги Cargo',
    overview: 'Документация крейта',
    reexports: 'Публичные реэкспорты',
    fields: 'Поля',
    variants: 'Варианты',
    traitMembers: 'Элементы трейта',
    methods: 'Методы impl',
    noItems: 'По текущему фильтру ничего не найдено.',
    resetFilters: 'Сбросить фильтры',
    noSearchMatches: 'По запросу ничего не найдено по всему workspace.',
    showMore: 'Показать ещё',
    showAll: 'Показать все',
    showing: 'Показано',
    of: 'из',
    loadError: 'Не удалось загрузить индекс API. Запустите `bun run build-api-data`.',
    crateLoadError: 'Не удалось загрузить данные крейта.',
    openMenu: 'Крейты',
    closeMenu: 'Закрыть',
    rootMod: 'root',
    noStdTitle: 'Поддерживает окружения #![no_std]',
    crateResult: 'крейт',
    jumpHint: 'Enter — открыть · Esc — закрыть',
  },
};

/* ── Deterministic Client-Side Rust Syntax Highlighter ───────────────────────
 * Matches `relega-light` & `relega-dark` CSS token roles exactly with zero bundle bloat.
 */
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
  /(\/\/[^\n]*|\/\*[\s\S]*?\*\/|r#*"[\s\S]*?"#*|"[^"\\]*(?:\\.[^"\\]*)*"|#!?\[[^\]]*\]|'[a-zA-Z_][a-zA-Z0-9_]*\b|\b0x[0-9a-fA-F_]+\b|\b\d[\d_]*(?:\.\d[\d_]*)?(?:[ui](?:8|16|32|64|128|size)|f(?:32|64))?\b|\b[a-zA-Z_][a-zA-Z0-9_]*!|\b[a-zA-Z_][a-zA-Z0-9_]*\b)/g;

function highlightRust(code: string): string {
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

    if (tok.startsWith('//') || tok.startsWith('/*')) {
      out += `<span class="rs-com">${safe}</span>`;
    } else if (tok.startsWith('"') || tok.startsWith('r"') || tok.startsWith('r#')) {
      out += `<span class="rs-str">${safe}</span>`;
    } else if (tok.startsWith('#[') || tok.startsWith('#![')) {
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
      // Check if followed directly by `(` or `::<` to style function names
      const nextSlice = code.slice(match.index + tok.length, match.index + tok.length + 4);
      if (nextSlice.startsWith('(') || nextSlice.startsWith('::<')) {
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

/**
 * Render crate & item rustdoc Markdown safely with inline backticks, lists,
 * headings, links, and syntax-highlighted Rust/TOML fenced code blocks.
 */
function renderRustdocMarkdown(md: string): string {
  if (!md || !md.trim()) return '';
  const lines = md.replace(/\r\n/g, '\n').split('\n');
  const html: string[] = [];
  let inCode = false;
  let codeLang = '';
  let codeLines: string[] = [];
  let listItems: string[] = [];
  let paraLines: string[] = [];

  const flushPara = () => {
    if (!paraLines.length) return;
    html.push(`<p>${formatInlineDoc(paraLines.join(' '))}</p>`);
    paraLines = [];
  };

  const flushList = () => {
    if (!listItems.length) return;
    html.push(`<ul>${listItems.map((li) => `<li>${formatInlineDoc(li)}</li>`).join('')}</ul>`);
    listItems = [];
  };

  const flushCode = () => {
    const raw = codeLines.join('\n').trimEnd();
    const isRust = !codeLang || /^(rust|rs|no_run|ignore|should_panic|compile_fail|edition\d+)/i.test(codeLang);
    const body = isRust ? highlightRust(raw) : escapeHtml(raw);
    const badge = isRust ? 'rust' : escapeHtml(codeLang);
    html.push(
      `<div class="api-doc-code"><div class="api-doc-code-bar"><span>${badge}</span></div><pre><code>${body}</code></pre></div>`
    );
    codeLines = [];
    codeLang = '';
  };

  for (const rawLine of lines) {
    const trimmed = rawLine.trim();
    if (trimmed.startsWith('```')) {
      if (inCode) {
        flushCode();
        inCode = false;
      } else {
        flushPara();
        flushList();
        inCode = true;
        codeLang = trimmed.slice(3).split(',')[0].trim();
      }
      continue;
    }

    if (inCode) {
      // Strip hidden rustdoc `# ` setup lines for cleaner reading
      if (rawLine === '#' || rawLine.startsWith('# ')) continue;
      codeLines.push(rawLine);
      continue;
    }

    if (!trimmed) {
      flushPara();
      flushList();
      continue;
    }

    const hMatch = trimmed.match(/^(#{1,4})\s+(.+)$/);
    if (hMatch) {
      flushPara();
      flushList();
      const level = Math.min(5, hMatch[1].length + 2);
      html.push(`<h${level}>${formatInlineDoc(hMatch[2])}</h${level}>`);
      continue;
    }

    const liMatch = trimmed.match(/^[-*]\s+(.+)$/);
    if (liMatch) {
      flushPara();
      listItems.push(liMatch[1]);
      continue;
    }

    if (listItems.length && /^\s{2,}/.test(rawLine)) {
      listItems[listItems.length - 1] += ` ${trimmed}`;
      continue;
    }

    flushList();
    paraLines.push(trimmed);
  }

  if (inCode) flushCode();
  flushPara();
  flushList();

  return html.join('');
}

function formatInlineDoc(text: string): string {
  // Handle Rust intra-doc links `[`Symbol`]`, `[label](path)`, external `[label](https://...)`, **bold**, and `code`.
  // Use placeholder tokens to avoid double-wrapping code spans inside links.
  const escaped = escapeHtml(text);
  const tokens: string[] = [];
  const stash = (html: string) => {
    const id = tokens.push(html) - 1;
    return `\u0000T${id}\u0000`;
  };

  let s = escaped;

  // 1. External markdown links: [label](https://...)
  s = s.replace(
    /\[([^\]]+)\]\((https?:\/\/[^)]+)\)/g,
    (_, label: string, url: string) =>
      stash(
        `<a href="${url}" target="_blank" rel="noopener noreferrer">${label.replace(
          /`([^`]+)`/g,
          '<code class="inline-code">$1</code>'
        )}</a>`
      )
  );

  // 2. Rust intra-doc links with explicit target: [label](path::To::Item)
  s = s.replace(
    /\[([^\]]+)\]\(([^)\s]+)\)/g,
    (_, label: string, target: string) => {
      const cleanTarget = target.replace(/^`|`$/g, '');
      const cleanLabel = label.replace(/`([^`]+)`/g, '<code class="inline-code">$1</code>');
      return stash(
        `<a href="#intradoc" class="api-intradoc" data-intradoc="${cleanTarget}" title="${cleanTarget}">${cleanLabel}</a>`
      );
    }
  );

  // 3. Rust shorthand intra-doc links: [`Item`] or [`mod::Item`]
  s = s.replace(
    /\[`([^`]+)`\]/g,
    (_, symbol: string) =>
      stash(
        `<a href="#intradoc" class="api-intradoc api-intradoc--code" data-intradoc="${symbol}" title="${symbol}"><code class="inline-code">${symbol}</code></a>`
      )
  );

  // 4. Plain inline code & bold
  s = s
    .replace(/`([^`]+)`/g, '<code class="inline-code">$1</code>')
    .replace(/\*\*([^*]+)\*\*/g, '<strong>$1</strong>');

  // 5. Restore stashed links
  return s.replace(/\u0000T(\d+)\u0000/g, (_, idx: string) => tokens[Number(idx)] ?? '');
}

interface RouteState {
  crateName: string;
  modFilter: string | null;
  itemTarget: string | null;
}

function parseHash(hash: string): RouteState {
  const clean = hash.replace(/^#\/?/, '');
  if (!clean) return { crateName: 'relega', modFilter: null, itemTarget: null };
  const parts = clean.split('/').map((part) => {
    try {
      return decodeURIComponent(part);
    } catch {
      // A truncated percent escape in a shared link must not break the whole explorer.
      return part;
    }
  });
  if (parts[0] === 'crate' && parts[1]) {
    let modFilter: string | null = null;
    let itemTarget: string | null = null;
    if (parts[2] === 'mod' && parts[3]) modFilter = parts.slice(3).join('/');
    else if (parts[2] === 'item' && parts[3]) itemTarget = parts.slice(3).join('/');
    return { crateName: parts[1], modFilter, itemTarget };
  }
  return { crateName: parts[0] || 'relega', modFilter: null, itemTarget: null };
}

function buildHash(crateName: string, modFilter?: string | null, itemTarget?: string | null): string {
  const base = `#crate/${encodeURIComponent(crateName)}`;
  if (itemTarget) return `${base}/item/${encodeURIComponent(itemTarget)}`;
  if (modFilter) return `${base}/mod/${encodeURIComponent(modFilter)}`;
  return base;
}

function getApiLayout() {
  const subbarEl = document.getElementById('api-subbar');
  const sidebarEl = document.getElementById('api-sidebar');
  const mainEl = document.getElementById('api-main');
  if (!subbarEl || !sidebarEl || !mainEl) return;
  return { subbarEl, sidebarEl, mainEl };
}

export async function mountApiExplorer(locale: Locale): Promise<void> {
  const t = COPY[locale];
  const layout = getApiLayout();
  if (!layout) return;
  const { subbarEl, sidebarEl, mainEl } = layout;

  const dataBase = `${SITE_BASE}/api-data`;
  let index: MasterIndex;
  try {
    const res = await fetch(`${dataBase}/index.json`);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    index = (await res.json()) as MasterIndex;
  } catch {
    mainEl.innerHTML = `<div class="api-error-panel"><p>${formatRichText(t.loadError)}</p></div>`;
    return;
  }

  const crateCache = new Map<string, CrateDetail>();
  const crateNames = index.crates.map((c) => c.name);
  const crateSet = new Set(crateNames);

  const state = {
    crateName: 'relega',
    modFilter: null as string | null,
    itemTarget: null as string | null,
    kindFilter: 'all' as 'all' | ItemKind,
    localQuery: '',
    sidebarFilter: '',
    visibleLimit: PAGE_BATCH,
    mobileRailOpen: false,
    searchFocusIdx: 0,
    crateDocUserOverride: null as boolean | null,
  };

  async function fetchCrate(name: string): Promise<CrateDetail> {
    const cached = crateCache.get(name);
    if (cached) return cached;
    const res = await fetch(`${dataBase}/crates/${encodeURIComponent(name)}.json`);
    if (!res.ok) throw new Error(`HTTP ${res.status}`);
    const data = (await res.json()) as CrateDetail;
    crateCache.set(name, data);
    return data;
  }

  function applyHashFromLocation() {
    syncLocaleHashLinks();
    const parsed = parseHash(window.location.hash);
    const targetCrate = crateSet.has(parsed.crateName) ? parsed.crateName : index.crates[0]?.name || 'relega';
    const crateChanged = targetCrate !== state.crateName;
    const scopeChanged =
      crateChanged || parsed.modFilter !== state.modFilter || parsed.itemTarget !== state.itemTarget;
    state.crateName = targetCrate;
    state.modFilter = parsed.modFilter;
    state.itemTarget = parsed.itemTarget;
    // A symbol selected in global search can be hidden by filters in the same crate.
    if (crateChanged || parsed.itemTarget) {
      state.kindFilter = 'all';
      state.localQuery = '';
      state.visibleLimit = PAGE_BATCH;
    }
    if (scopeChanged) {
      state.crateDocUserOverride = null;
    }
  }

  function navigate(crateName: string, modFilter: string | null = null, itemTarget: string | null = null) {
    const nextHash = buildHash(crateName, modFilter, itemTarget);
    if (window.location.hash !== nextHash) {
      window.location.hash = nextHash;
    } else {
      void renderCurrentCrate();
    }
  }

  function setMobileRailOpen(open: boolean) {
    state.mobileRailOpen = open;
    sidebarEl.classList.toggle('is-open', open);
    const toggle = document.getElementById('api-mobile-rail-toggle');
    toggle?.setAttribute('aria-expanded', String(open));
    const focusTarget = open ? document.getElementById('api-rail-close') : toggle;
    focusTarget?.focus({ preventScroll: true });
  }

  /* ── Render Sticky Apparatus Subbar ──────────────────────────────────────── */
  function renderSubbar() {
    const curIdx = crateNames.indexOf(state.crateName);
    const prevCrate = curIdx > 0 ? crateNames[curIdx - 1] : null;
    const nextCrate = curIdx >= 0 && curIdx < crateNames.length - 1 ? crateNames[curIdx + 1] : null;

    const optgroups = index.groups
      .map((g) => {
        const groupCrates = index.crates.filter((c) => c.groupId === g.id);
        const label = locale === 'ru' ? g.labelRu : g.labelEn;
        const options = groupCrates
          .map(
            (c) =>
              `<option value="${escapeHtml(c.name)}"${c.name === state.crateName ? ' selected' : ''}>${escapeHtml(
                c.name
              )} (${c.totalItems})</option>`
          )
          .join('');
        return `<optgroup label="${escapeHtml(label)}">${options}</optgroup>`;
      })
      .join('');

    subbarEl.innerHTML = `
      <div class="api-subbar-inner">
        <div class="api-subbar-left">
          <button type="button" class="api-mobile-rail-btn" id="api-mobile-rail-toggle" aria-controls="api-sidebar" aria-expanded="${
            state.mobileRailOpen ? 'true' : 'false'
          }">
            <svg viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" aria-hidden="true"><path d="M4 6h16M4 12h16M4 18h10"/></svg>
            <span>${t.openMenu}</span>
          </button>

          <div class="api-switcher-group">
            <button type="button" class="api-step-btn" id="api-prev-crate" title="${
              prevCrate ? `${t.prevCrate}: ${prevCrate}` : t.prevCrate
            }" ${prevCrate ? '' : 'disabled'} aria-label="${t.prevCrate}">←</button>

            <label class="api-select-wrap" aria-label="${t.crateSwitcher}">
              <span class="api-select-prefix">crate</span>
              <select id="api-crate-select" class="api-crate-select">${optgroups}</select>
            </label>

            <button type="button" class="api-step-btn" id="api-next-crate" title="${
              nextCrate ? `${t.nextCrate}: ${nextCrate}` : t.nextCrate
            }" ${nextCrate ? '' : 'disabled'} aria-label="${t.nextCrate}">→</button>
          </div>
        </div>

        <div class="api-global-search" id="api-global-search">
          <svg class="api-search-icon" viewBox="0 0 24 24" width="15" height="15" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true">
            <circle cx="10.5" cy="10.5" r="7" />
            <path d="m16 16 5 5" />
          </svg>
          <input
            type="search"
            id="api-global-input"
            class="api-global-input"
            placeholder="${escapeHtml(t.globalPlaceholder(index.totalCrates))}"
            autocomplete="off"
            spellcheck="false"
            aria-label="${escapeHtml(t.globalPlaceholder(index.totalCrates))}"
          />
          <kbd class="api-search-slash" aria-hidden="true">/</kbd>
          <div id="api-global-results" class="api-global-results" hidden></div>
        </div>

        <div class="api-subbar-stats" aria-label="Workspace telemetry">
          <span class="api-stat-chip"><strong>${index.totalCrates}</strong> ${t.crates}</span>
          <span class="api-stat-sep" aria-hidden="true">·</span>
          <span class="api-stat-chip"><strong>${index.totalItems.toLocaleString(
            locale === 'ru' ? 'ru-RU' : 'en-US'
          )}</strong> ${t.items}</span>
        </div>
      </div>
    `;

    const selectEl = document.getElementById('api-crate-select') as HTMLSelectElement | null;
    selectEl?.addEventListener('change', () => {
      navigate(selectEl.value);
    });

    document.getElementById('api-prev-crate')?.addEventListener('click', () => {
      if (prevCrate) navigate(prevCrate);
    });
    document.getElementById('api-next-crate')?.addEventListener('click', () => {
      if (nextCrate) navigate(nextCrate);
    });

    document.getElementById('api-mobile-rail-toggle')?.addEventListener('click', () => {
      setMobileRailOpen(!state.mobileRailOpen);
    });

    const input = subbarEl.querySelector<HTMLInputElement>('#api-global-input');
    const panel = subbarEl.querySelector<HTMLElement>('#api-global-results');
    if (input && panel) wireGlobalSearch(input, panel);
  }

  function wireGlobalSearch(input: HTMLInputElement, panel: HTMLElement) {
    interface Hit {
      type: 'crate' | 'item';
      crateName: string;
      kind: string;
      name: string;
      sub: string;
      summary: string;
      score: number;
    }

    let currentHits: Hit[] = [];

    function runSearch(raw: string) {
      const q = raw.trim().toLowerCase();
      if (!q) {
        panel.hidden = true;
        currentHits = [];
        return;
      }

      const hits: Hit[] = [];

      // 1. Crate name matches
      for (const c of index.crates) {
        const nameLower = c.name.toLowerCase();
        const descLower = c.description.toLowerCase();
        if (nameLower.includes(q) || descLower.includes(q)) {
          const score =
            nameLower === q ? 120 : nameLower.startsWith(q) ? 95 : nameLower.includes(q) ? 75 : 35;
          hits.push({
            type: 'crate',
            crateName: c.name,
            kind: 'crate',
            name: c.name,
            sub: `${c.totalItems} ${t.items}`,
            summary: c.description,
            score,
          });
        }
      }

      // 2. Symbol matches across all 3,601 items
      for (const tuple of index.search) {
        const [crateIdx, kindCode, name, modName, summary] = tuple;
        const nameLower = name.toLowerCase();
        const modLower = modName.toLowerCase();
        const sumLower = summary.toLowerCase();
        let score = 0;
        if (nameLower === q) score = 110;
        else if (nameLower.startsWith(q)) score = 88;
        else if (nameLower.includes(q)) score = 62;
        else if (modLower.includes(q)) score = 38;
        else if (sumLower.includes(q)) score = 20;

        if (score > 0) {
          const crate = index.crates[crateIdx];
          if (!crate) continue;
          hits.push({
            type: 'item',
            crateName: crate.name,
            kind: CODE_TO_KIND[kindCode] || 'struct',
            name,
            sub: modName ? `${crate.name}::${modName}` : crate.name,
            summary,
            score,
          });
        }
      }

      hits.sort((a, b) => b.score - a.score || a.name.length - b.name.length);
      currentHits = hits.slice(0, 18);
      state.searchFocusIdx = 0;
      renderHits();
    }

    function renderHits() {
      if (!currentHits.length) {
        panel.innerHTML = `<div class="api-search-empty">${escapeHtml(t.noSearchMatches)}</div>`;
        panel.hidden = false;
        return;
      }

      panel.innerHTML = `
        <div class="api-search-list" role="listbox">
          ${currentHits
            .map(
              (h, idx) => `
            <button
              type="button"
              class="api-search-hit${idx === state.searchFocusIdx ? ' is-focused' : ''}"
              data-hit-idx="${idx}"
              role="option"
              aria-selected="${idx === state.searchFocusIdx ? 'true' : 'false'}"
            >
              <span class="api-kind-badge api-kind--${escapeHtml(h.kind)}">${
                h.kind === 'crate' ? t.crateResult : h.kind
              }</span>
              <span class="api-hit-body">
                <span class="api-hit-top">
                  <strong>${escapeHtml(h.name)}</strong>
                  <code>${escapeHtml(h.sub)}</code>
                </span>
                ${h.summary ? `<span class="api-hit-sum">${escapeHtml(h.summary)}</span>` : ''}
              </span>
            </button>
          `
            )
            .join('')}
        </div>
        <div class="api-search-foot">${escapeHtml(t.jumpHint)}</div>
      `;
      panel.hidden = false;

      panel.querySelectorAll<HTMLButtonElement>('.api-search-hit').forEach((btn) => {
        btn.addEventListener('click', () => {
          const hit = currentHits[Number(btn.dataset.hitIdx)];
          if (!hit) return;
          panel.hidden = true;
          input.value = '';
          if (hit.type === 'crate') navigate(hit.crateName);
          else navigate(hit.crateName, null, hit.name);
        });
      });
    }

    input.addEventListener('input', () => runSearch(input.value));
    input.addEventListener('focus', () => {
      if (input.value.trim()) runSearch(input.value);
    });
    input.addEventListener('keydown', (ev) => {
      if (ev.key === 'Escape') {
        panel.hidden = true;
        input.blur();
      } else if (ev.key === 'ArrowDown' && currentHits.length) {
        ev.preventDefault();
        state.searchFocusIdx = (state.searchFocusIdx + 1) % currentHits.length;
        renderHits();
      } else if (ev.key === 'ArrowUp' && currentHits.length) {
        ev.preventDefault();
        state.searchFocusIdx = (state.searchFocusIdx - 1 + currentHits.length) % currentHits.length;
        renderHits();
      } else if (ev.key === 'Enter' && currentHits[state.searchFocusIdx]) {
        ev.preventDefault();
        const hit = currentHits[state.searchFocusIdx];
        panel.hidden = true;
        input.value = '';
        if (hit.type === 'crate') navigate(hit.crateName);
        else navigate(hit.crateName, null, hit.name);
      }
    });
  }

  /* ── Render Unified Continuous-Bus Sidebar (All 40 Crates + Active Modules) ─ */
  function renderSidebar(activeCrate: CrateDetail | null) {
    const q = state.sidebarFilter.trim().toLowerCase();

    const groupsHtml = index.groups
      .map((g) => {
        const crates = index.crates.filter(
          (c) =>
            c.groupId === g.id &&
            (!q || c.name.toLowerCase().includes(q) || c.description.toLowerCase().includes(q))
        );
        if (!crates.length) return '';
        const label = locale === 'ru' ? g.labelRu : g.labelEn;
        const hasActive = crates.some((c) => c.name === state.crateName);
        const openAttr = hasActive || Boolean(q) || g.id === 'core' ? ' open' : '';

        const listHtml = crates
          .map((c) => {
            const isCurrent = c.name === state.crateName;
            const modSublist =
              isCurrent && activeCrate && activeCrate.modules.length > 1
                ? `<ul class="api-rail-mods">
                    <li>
                      <a href="${buildHash(c.name)}" class="api-rail-mod-link${
                        !state.modFilter ? ' is-current' : ''
                      }" data-mod-link="">
                        <span>${t.allModules}</span>
                        <span class="api-rail-count">${activeCrate.items.length}</span>
                      </a>
                    </li>
                    ${activeCrate.modules
                      .filter((m) => m.count > 0)
                      .map(
                        (m) => `
                      <li>
                        <a href="${buildHash(c.name, m.name)}" class="api-rail-mod-link${
                          state.modFilter === m.name ? ' is-current' : ''
                        }" data-mod-link="${escapeHtml(m.name)}">
                          <span>${escapeHtml(m.name === 'root' ? t.rootMod : m.name)}</span>
                          <span class="api-rail-count">${m.count}</span>
                        </a>
                      </li>`
                      )
                      .join('')}
                  </ul>`
                : '';

            return `
              <li class="api-rail-item${isCurrent ? ' is-active-crate' : ''}">
                <a
                  href="${buildHash(c.name)}"
                  class="api-rail-crate-link"
                  data-crate-link="${escapeHtml(c.name)}"
                  aria-current="${isCurrent ? 'page' : 'false'}"
                >
                  <span class="api-rail-crate-name">${escapeHtml(c.name)}</span>
                  <span class="api-rail-count">${c.totalItems}</span>
                </a>
                ${modSublist}
              </li>`;
          })
          .join('');

        return `
          <details class="api-rail-group" data-layer="${g.layer}"${openAttr}>
            <summary>
              <span class="api-rail-pad" aria-hidden="true"></span>
              <span class="api-rail-group-label">${escapeHtml(label)}</span>
              <span class="api-rail-group-count">${crates.length}</span>
              <span class="api-rail-chevron" aria-hidden="true"></span>
            </summary>
            <ul class="api-rail-list">${listHtml}</ul>
          </details>
        `;
      })
      .join('');

    sidebarEl.innerHTML = `
      <div class="api-rail-head">
        <input
          type="search"
          id="api-rail-filter"
          class="api-rail-filter"
          value="${escapeHtml(state.sidebarFilter)}"
          placeholder="${escapeHtml(t.filterCrates)}"
          aria-label="${escapeHtml(t.filterCrates)}"
          spellcheck="false"
        />
        <button type="button" class="api-rail-close" id="api-rail-close" aria-label="${t.closeMenu}">×</button>
      </div>
      <nav class="api-rail-nav" aria-label="${escapeHtml(t.allCrates)}">
        ${groupsHtml || `<p class="api-rail-empty">${escapeHtml(t.noItems)}</p>`}
      </nav>
    `;

    const filterInput = document.getElementById('api-rail-filter') as HTMLInputElement | null;
    filterInput?.addEventListener('input', () => {
      state.sidebarFilter = filterInput.value;
      const caret = filterInput.selectionStart ?? state.sidebarFilter.length;
      renderSidebar(activeCrate);
      const nextInput = document.getElementById('api-rail-filter') as HTMLInputElement | null;
      if (nextInput) {
        nextInput.focus();
        nextInput.setSelectionRange(caret, caret);
      }
    });

    document.getElementById('api-rail-close')?.addEventListener('click', () => {
      setMobileRailOpen(false);
    });

    sidebarEl.querySelectorAll<HTMLAnchorElement>('[data-crate-link]').forEach((a) => {
      a.addEventListener('click', (ev) => {
        ev.preventDefault();
        const target = a.dataset.crateLink;
        if (!target) return;
        if (state.mobileRailOpen) setMobileRailOpen(false);
        navigate(target, null, null);
      });
    });

    sidebarEl.querySelectorAll<HTMLAnchorElement>('[data-mod-link]').forEach((a) => {
      a.addEventListener('click', (ev) => {
        ev.preventDefault();
        const mod = a.dataset.modLink || null;
        if (state.mobileRailOpen) setMobileRailOpen(false);
        navigate(state.crateName, mod, null);
      });
    });
  }

  /* ── Render Crate Specification & Item Cards ─────────────────────────────── */
  function renderCrateMain(crate: CrateDetail, shouldScroll = false) {
    const group = index.groups.find((g) => g.id === crate.groupId);
    const groupLabel = group ? (locale === 'ru' ? group.labelRu : group.labelEn) : crate.groupId;
    const ghCrateUrl =
      crate.relDir === '.' ? GITHUB_REPO : `${GITHUB_REPO}/tree/main/${crate.relDir}`;
    const cargoCmd = `cargo add ${crate.name}`;

    // Filter items by module, kind, and in-crate query
    const q = state.localQuery.trim().toLowerCase();
    const modScoped = state.modFilter
      ? crate.items.filter((it) => it.module === state.modFilter)
      : crate.items;

    const kindCounts: Record<ItemKind, number> = {
      struct: 0,
      enum: 0,
      trait: 0,
      fn: 0,
      macro: 0,
      type: 0,
      const: 0,
    };
    for (const it of modScoped) kindCounts[it.kind]++;

    const filtered = modScoped.filter((it) => {
      if (state.kindFilter !== 'all' && it.kind !== state.kindFilter) return false;
      if (!q) return true;
      return (
        it.name.toLowerCase().includes(q) ||
        it.sig.toLowerCase().includes(q) ||
        it.module.toLowerCase().includes(q) ||
        it.summary.toLowerCase().includes(q)
      );
    });

    // If deep-linked to an item beyond the current visible batch, expand limit to include it
    if (state.itemTarget) {
      const targetIdx = filtered.findIndex((it) => it.name === state.itemTarget);
      if (targetIdx >= state.visibleLimit) {
        state.visibleLimit = targetIdx + 24;
      }
    }

    const visibleItems = filtered.slice(0, state.visibleLimit);
    const remaining = filtered.length - visibleItems.length;

    const depsChips = crate.workspaceDeps
      .map((dep) =>
        crateSet.has(dep)
          ? `<a href="${buildHash(dep)}" class="api-dep-pill" data-dep-crate="${escapeHtml(
              dep
            )}">${escapeHtml(dep)}</a>`
          : `<span class="api-dep-pill is-static">${escapeHtml(dep)}</span>`
      )
      .join('');

    const depsHtml = crate.workspaceDeps.length
      ? crate.workspaceDeps.length > 10
        ? `<details class="api-meta-collapse">
            <summary>
              <span class="api-meta-label">${t.workspaceDeps} (${crate.workspaceDeps.length})</span>
              <span class="api-drawer-chevron" aria-hidden="true"></span>
            </summary>
            <div class="api-chip-row">${depsChips}</div>
          </details>`
        : `<div class="api-meta-block">
            <span class="api-meta-label">${t.workspaceDeps}</span>
            <div class="api-chip-row">${depsChips}</div>
          </div>`
      : '';

    const featChips = crate.features
      .map((f) => `<code class="api-feat-pill">${escapeHtml(f)}</code>`)
      .join('');

    const featuresHtml = crate.features.length
      ? crate.features.length > 12
        ? `<details class="api-meta-collapse">
            <summary>
              <span class="api-meta-label">${t.features} (${crate.features.length})</span>
              <span class="api-drawer-chevron" aria-hidden="true"></span>
            </summary>
            <div class="api-chip-row">${featChips}</div>
          </details>`
        : `<div class="api-meta-block">
            <span class="api-meta-label">${t.features} (${crate.features.length})</span>
            <div class="api-chip-row">${featChips}</div>
          </div>`
      : '';

    const autoOpenCrateDoc =
      !state.modFilter && !state.itemTarget && state.kindFilter === 'all' && !q;
    const isCrateDocOpen = state.crateDocUserOverride ?? autoOpenCrateDoc;

    const crateDocHtml = crate.crateDoc
      ? `<details id="api-crate-doc-drawer" class="api-overview-drawer"${isCrateDocOpen ? ' open' : ''}>
          <summary>
            <span>${t.overview}</span>
            <span class="api-drawer-chevron" aria-hidden="true"></span>
          </summary>
          <div class="api-doc-prose">${renderRustdocMarkdown(crate.crateDoc)}</div>
        </details>`
      : '';

    const activeMod = state.modFilter
      ? crate.modules.find((m) => m.name === state.modFilter) ?? null
      : null;

    const modContextHtml = state.modFilter
      ? `<div class="api-mod-context" data-layer="${crate.layer}">
          <div class="api-mod-context-head">
            <div class="api-mod-context-ident">
              <span class="api-mod-context-name">mod ${escapeHtml(
                state.modFilter === 'root' ? t.rootMod : state.modFilter
              )}</span>
              <span class="api-mod-context-count">${modScoped.length} ${t.items}</span>
            </div>
            <div class="api-mod-context-actions">
              ${
                activeMod?.file
                  ? `<a href="${GITHUB_REPO}/blob/main/${activeMod.file}" target="_blank" rel="noopener noreferrer" class="api-line-link">${escapeHtml(
                      activeMod.file.split('/').pop() || activeMod.file
                    )} ↗</a>`
                  : ''
              }
              <button type="button" class="api-mod-context-clear" id="api-mod-context-clear">${t.allModules}</button>
            </div>
          </div>
          ${
            activeMod?.doc
              ? `<div class="api-mod-context-doc api-doc-prose">${renderRustdocMarkdown(activeMod.doc)}</div>`
              : ''
          }
        </div>`
      : '';

    const reexportsHtml = crate.reexports.length
      ? `<details class="api-overview-drawer">
          <summary>
            <span>${t.reexports} (${crate.reexports.length})</span>
            <span class="api-drawer-chevron" aria-hidden="true"></span>
          </summary>
          <div class="api-reexport-list">
            ${crate.reexports
              .map(
                (r) => `
              <div class="api-reexport-row">
                ${r.cfg ? `<span class="api-cfg-pill">cfg(${escapeHtml(r.cfg)})</span>` : ''}
                <code class="api-reexport-sig">${highlightRust(r.sig)}</code>
              </div>`
              )
              .join('')}
          </div>
        </details>`
      : '';

    const kindTabsHtml = [
      `<button type="button" class="api-kind-tab${state.kindFilter === 'all' ? ' is-active' : ''}" data-kind="all" aria-pressed="${state.kindFilter === 'all'}">${
        t.allKinds
      } <span>${modScoped.length}</span></button>`,
      ...KIND_ORDER.filter((k) => kindCounts[k] > 0).map(
        (k) =>
          `<button type="button" class="api-kind-tab${state.kindFilter === k ? ' is-active' : ''}" data-kind="${k}" aria-pressed="${state.kindFilter === k}">
            <i class="api-kind-dot api-kind--${k}" aria-hidden="true"></i>
            ${t.kindLabels[k]}
            <span>${kindCounts[k]}</span>
          </button>`
      ),
    ].join('');

    const itemsHtml = visibleItems.length
      ? visibleItems.map((item) => renderItemCard(crate, item)).join('')
      : `<div class="api-empty-state">
          <p>${escapeHtml(t.noItems)}</p>
          <button type="button" class="btn-limestone" id="api-reset-filters">${t.resetFilters}</button>
        </div>`;

    const paginationHtml =
      remaining > 0
        ? `<div class="api-pagination">
            <span class="api-pagination-note">${t.showing} ${visibleItems.length} ${t.of} ${filtered.length}</span>
            <div class="api-pagination-actions">
              <button type="button" class="btn-limestone" id="api-show-more">${t.showMore} (+${Math.min(
                120,
                remaining
              )})</button>
              <button type="button" class="btn-limestone" id="api-show-all">${t.showAll} (${
                filtered.length
              })</button>
            </div>
          </div>`
        : '';

    mainEl.innerHTML = `
      <header class="api-crate-head" data-layer="${crate.layer}">
        <div class="api-crate-title-row">
          <h1 class="api-crate-title">${escapeHtml(crate.name)}</h1>
          <div class="api-crate-badges">
            <span class="api-layer-pill" data-layer="${crate.layer}">${escapeHtml(groupLabel)}</span>
            <span class="api-version-pill">v${escapeHtml(crate.version)}</span>
            ${
              crate.noStd
                ? `<span class="api-nostd-pill" title="${escapeHtml(t.noStdTitle)}">#![no_std]</span>`
                : ''
            }
          </div>
        </div>

        ${crate.description ? `<p class="api-crate-desc">${formatRichText(crate.description)}</p>` : ''}

        <div class="api-crate-action-bar">
          <div class="api-install-rail">
            <span class="api-install-prompt" aria-hidden="true">$</span>
            <code>${escapeHtml(cargoCmd)}</code>
            <button type="button" class="api-copy-btn" data-copy-cmd="${escapeHtml(cargoCmd)}">${t.copy}</button>
          </div>
          <div class="api-crate-facts">
            <span><strong>${crate.modules.length}</strong> ${t.modules}</span>
            <span>·</span>
            <span><strong>${crate.items.length}</strong> ${t.items}</span>
            <span>·</span>
            <a href="${ghCrateUrl}" target="_blank" rel="noopener noreferrer" class="api-src-ext">${t.source} ↗</a>
          </div>
        </div>

        ${depsHtml}
        ${featuresHtml}
      </header>

      ${crateDocHtml}
      ${reexportsHtml}

      <section id="api-items-section" class="api-items-section" aria-label="Public API items">
        ${modContextHtml}
        <div class="api-toolbar">
          <div class="api-kind-tabs" role="group" aria-label="${t.kindFilter}">${kindTabsHtml}</div>
          <div class="api-toolbar-right">
            ${
              state.modFilter
                ? `<button type="button" class="api-active-mod-chip" id="api-clear-mod" title="${t.allModules}">
                    <span>mod ${escapeHtml(state.modFilter)}</span>
                    <span aria-hidden="true">×</span>
                  </button>`
                : ''
            }
            <input
              type="search"
              id="api-local-filter"
              class="api-local-filter"
              value="${escapeHtml(state.localQuery)}"
              placeholder="${escapeHtml(`${t.filterItems} ${crate.name}…`)}"
              aria-label="${escapeHtml(`${t.filterItems} ${crate.name}`)}"
              spellcheck="false"
            />
          </div>
        </div>

        <div class="api-items-list">${itemsHtml}</div>
        ${paginationHtml}
      </section>
    `;

    // Wire interactions
    mainEl.querySelectorAll<HTMLButtonElement>('[data-copy-cmd]').forEach((btn) => {
      btn.addEventListener('click', async () => {
        const cmd = btn.dataset.copyCmd || '';
        try {
          await navigator.clipboard.writeText(cmd);
          btn.textContent = t.copied;
          btn.classList.add('is-copied');
          setTimeout(() => {
            btn.textContent = t.copy;
            btn.classList.remove('is-copied');
          }, 1600);
        } catch {
          // clipboard unavailable in restricted contexts
        }
      });
    });

    mainEl.querySelectorAll<HTMLAnchorElement>('[data-dep-crate]').forEach((a) => {
      a.addEventListener('click', (ev) => {
        ev.preventDefault();
        const dep = a.dataset.depCrate;
        if (dep) navigate(dep);
      });
    });

    mainEl.querySelectorAll<HTMLButtonElement>('.api-kind-tab[data-kind]').forEach((btn) => {
      btn.addEventListener('click', () => {
        if (state.kindFilter === btn.dataset.kind) return;
        state.kindFilter = (btn.dataset.kind as 'all' | ItemKind) || 'all';
        state.visibleLimit = PAGE_BATCH;
        renderCrateMain(crate);
        mainEl.querySelector<HTMLButtonElement>('.api-kind-tab.is-active')?.focus({ preventScroll: true });
      });
    });

    const localInput = document.getElementById('api-local-filter') as HTMLInputElement | null;
    localInput?.addEventListener('input', () => {
      state.localQuery = localInput.value;
      state.visibleLimit = PAGE_BATCH;
      const caret = localInput.selectionStart ?? state.localQuery.length;
      renderCrateMain(crate);
      const next = document.getElementById('api-local-filter') as HTMLInputElement | null;
      if (next) {
        next.focus();
        next.setSelectionRange(caret, caret);
      }
    });

    const crateDocDrawer = document.getElementById('api-crate-doc-drawer') as HTMLDetailsElement | null;
    crateDocDrawer?.addEventListener('toggle', () => {
      state.crateDocUserOverride = crateDocDrawer.open;
    });

    document.getElementById('api-clear-mod')?.addEventListener('click', () => {
      navigate(crate.name, null, null);
    });

    document.getElementById('api-mod-context-clear')?.addEventListener('click', () => {
      navigate(crate.name, null, null);
    });

    document.getElementById('api-reset-filters')?.addEventListener('click', () => {
      state.kindFilter = 'all';
      state.localQuery = '';
      if (state.modFilter) {
        navigate(crate.name, null, null);
      } else {
        renderCrateMain(crate);
      }
    });

    document.getElementById('api-show-more')?.addEventListener('click', () => {
      state.visibleLimit += 120;
      renderCrateMain(crate);
    });

    document.getElementById('api-show-all')?.addEventListener('click', () => {
      state.visibleLimit = filtered.length;
      renderCrateMain(crate);
    });

    mainEl.querySelectorAll<HTMLAnchorElement>('[data-jump-mod]').forEach((a) => {
      a.addEventListener('click', (ev) => {
        ev.preventDefault();
        const mod = a.dataset.jumpMod || null;
        navigate(crate.name, mod, null);
      });
    });

    // Resolve clickable Rust intra-doc links to local module/item or workspace-wide symbol
    mainEl.querySelectorAll<HTMLAnchorElement>('[data-intradoc]').forEach((a) => {
      a.addEventListener('click', (ev) => {
        ev.preventDefault();
        const raw = (a.dataset.intradoc || '').replace(/^crate::/, '').trim();
        if (!raw) return;
        const clean = raw.replace(/\(\)$/, '');
        const lastSeg = clean.split('::').pop() || clean;

        if (clean === `Self::${lastSeg}`) {
          const member = a.closest('.api-item-card')?.querySelector<HTMLElement>(
            `[data-member-name="${CSS.escape(lastSeg)}"]`
          );
          const drawer = member?.closest('details');
          if (member && drawer) {
            drawer.open = true;
            member.tabIndex = -1;
            member.focus({ preventScroll: true });
            member.scrollIntoView({ block: 'center' });
            return;
          }
        }

        // 1. Exact module match in current crate
        const modHit = crate.modules.find((m) => m.name === clean || m.name.endsWith(`::${clean}`));
        if (modHit) {
          navigate(crate.name, modHit.name, null);
          return;
        }
        // 2. Exact item match in current crate
        const localHit = crate.items.find(
          (it) => it.name === clean || it.name === lastSeg || `${it.module}::${it.name}` === clean
        );
        if (localHit) {
          navigate(crate.name, null, localHit.name);
          return;
        }
        // 3. Crate match across workspace
        const crateSlug = clean.replace(/_/g, '-');
        if (crateSet.has(crateSlug)) {
          navigate(crateSlug, null, null);
          return;
        }
        // 4. Global symbol search match across all 40 crates
        const globalHit = index.search.find(
          ([, , name, mod]) =>
            name === clean || name === lastSeg || (mod && `${mod}::${name}` === clean)
        );
        if (globalHit) {
          const targetCrate = index.crates[globalHit[0]];
          if (targetCrate) {
            navigate(targetCrate.name, null, globalHit[2]);
            return;
          }
        }
        // 5. Fallback: populate global search input with the symbol so user sees closest matches
        const searchInput = document.getElementById('api-global-input') as HTMLInputElement | null;
        if (searchInput) {
          searchInput.value = lastSeg;
          searchInput.focus();
          searchInput.dispatchEvent(new Event('input', { bubbles: true }));
        }
      });
    });

    if (!shouldScroll || (!state.itemTarget && !state.modFilter)) return;
    const target = state.itemTarget
      ? mainEl.querySelector<HTMLElement>(`[data-item-name="${CSS.escape(state.itemTarget)}"]`)
      : document.getElementById('api-items-section');
    if (!target) return;
    if (state.itemTarget) target.classList.add('is-target');
    requestAnimationFrame(() => {
      const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)').matches;
      target.scrollIntoView({ behavior: reducedMotion ? 'instant' : 'smooth', block: 'start' });
    });
  }

  function renderItemCard(crate: CrateDetail, item: ApiItem): string {
    const ghLineUrl = `${GITHUB_REPO}/blob/main/${item.file}#L${item.line}`;
    const itemHash = buildHash(crate.name, null, item.name);
    const modChip =
      item.module !== 'root'
        ? `<a href="${buildHash(crate.name, item.module)}" class="api-item-mod" data-jump-mod="${escapeHtml(
            item.module
          )}">${escapeHtml(item.module)}</a>`
        : '';

    const membersLabel =
      item.kind === 'struct'
        ? t.fields
        : item.kind === 'enum'
          ? t.variants
          : t.traitMembers;

    const membersDrawer =
      item.members && item.members.length
        ? `<details class="api-members-drawer"${item.members.length <= 8 ? ' open' : ''}>
            <summary>
              <span>${membersLabel} (${item.members.length})</span>
              <span class="api-drawer-chevron" aria-hidden="true"></span>
            </summary>
            <div class="api-members-table">
              ${item.members
                .map(
                  (m) => `
                <div class="api-member-row" data-member-name="${escapeHtml(m.name)}">
                  <code class="api-member-sig">${highlightRust(m.sig)}</code>
                  ${m.doc ? `<span class="api-member-doc">${formatRichText(m.doc)}</span>` : ''}
                </div>`
                )
                .join('')}
            </div>
          </details>`
        : '';

    const methodsDrawer =
      item.methods && item.methods.length
        ? `<details class="api-members-drawer"${item.methods.length <= 6 && !item.members?.length ? ' open' : ''}>
            <summary>
              <span>${t.methods} (${item.methods.length})</span>
              <span class="api-drawer-chevron" aria-hidden="true"></span>
            </summary>
            <div class="api-members-table">
              ${item.methods
                .map(
                  (m) => `
                <div class="api-member-row" data-member-name="${escapeHtml(m.name)}">
                  <div class="api-member-sig-line">
                    <code class="api-member-sig">${highlightRust(m.sig)}</code>
                    ${
                      m.line
                        ? `<a class="api-line-link" href="${GITHUB_REPO}/blob/main/${item.file}#L${m.line}" target="_blank" rel="noopener noreferrer">L${m.line}</a>`
                        : ''
                    }
                  </div>
                  ${m.doc ? `<span class="api-member-doc">${formatRichText(m.doc)}</span>` : ''}
                </div>`
                )
                .join('')}
            </div>
          </details>`
        : '';

    const docBlock = item.doc
      ? `<div class="api-item-doc api-doc-prose">${renderRustdocMarkdown(item.doc)}</div>`
      : '';

    return `
      <article class="api-item-card" data-item-name="${escapeHtml(item.name)}" data-kind="${item.kind}">
        <div class="api-item-head">
          <div class="api-item-ident">
            <span class="api-kind-badge api-kind--${item.kind}">${t.kindLabels[item.kind]}</span>
            <a href="${itemHash}" class="api-item-name">${escapeHtml(item.name)}</a>
            ${modChip}
            ${item.cfg ? `<span class="api-cfg-pill">#[cfg(${escapeHtml(item.cfg)})]</span>` : ''}
          </div>
          <a href="${ghLineUrl}" target="_blank" rel="noopener noreferrer" class="api-line-link">${escapeHtml(
            item.file.split('/').pop() || 'src'
          )}:${item.line} ↗</a>
        </div>

        <div class="api-sig-plate">
          <pre><code>${highlightRust(item.sig)}</code></pre>
        </div>

        ${docBlock}
        ${membersDrawer}
        ${methodsDrawer}
      </article>
    `;
  }

  async function renderCurrentCrate() {
    applyHashFromLocation();
    const { crateName } = state;
    renderSubbar();
    renderSidebar(crateCache.get(crateName) ?? null);

    try {
      const detail = await fetchCrate(crateName);
      if (state.crateName !== crateName) return;
      renderSidebar(detail);
      renderCrateMain(detail, true);
      if (!state.itemTarget && !state.modFilter) {
        window.scrollTo({ top: 0, behavior: 'instant' as ScrollBehavior });
      }
    } catch {
      if (state.crateName !== crateName) return;
      mainEl.innerHTML = `<div class="api-error-panel"><p>${escapeHtml(t.crateLoadError)}</p></div>`;
    }
  }

  // Dismiss stale results before an intra-doc link can open a new search.
  document.addEventListener('click', (ev) => {
    const panel = document.getElementById('api-global-results');
    if (panel && !subbarEl.contains(ev.target as Node)) panel.hidden = true;
  }, { capture: true });

  window.addEventListener('keydown', (ev) => {
    if (ev.key === 'Escape' && state.mobileRailOpen) {
      setMobileRailOpen(false);
      return;
    }
    // Global `/` shortcut to focus workspace API search
    if (
      ev.key === '/' &&
      !ev.metaKey &&
      !ev.ctrlKey &&
      !ev.altKey &&
      !(ev.target instanceof HTMLInputElement) &&
      !(ev.target instanceof HTMLTextAreaElement) &&
      !(ev.target instanceof HTMLSelectElement)
    ) {
      const input = document.getElementById('api-global-input') as HTMLInputElement | null;
      if (input) {
        ev.preventDefault();
        input.focus();
        input.select();
      }
    }
  });

  window.addEventListener('hashchange', () => {
    void renderCurrentCrate();
  });

  await renderCurrentCrate();
}
