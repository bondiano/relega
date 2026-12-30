import { escapeHtml } from './rich-text';
import { GITHUB_REPO, SITE_BASE, withBase, type Locale } from './site';

interface HoverMember {
  name: string;
  sig: string;
  doc?: string;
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

const GUIDE_TITLES: Record<Locale, Record<string, string>> = {
  en: {
    architecture: 'Architecture',
    operations: 'Operations',
    storage: 'Storage',
    cluster: 'Cluster',
    flows: 'Flows',
    dialogs: 'Dialogs',
    dsl: 'DSL',
    testing: 'Testing',
    agents: 'AI Agents',
    mcp: 'MCP',
    otel: 'Telemetry',
    'omni-channel': 'Omni-Channel',
    'discord-guide': 'Discord',
    esp32: 'ESP32',
  },
  ru: {
    architecture: 'Архитектура',
    operations: 'Эксплуатация',
    storage: 'Хранилища',
    cluster: 'Кластер',
    flows: 'Потоки',
    dialogs: 'Диалоги',
    dsl: 'DSL',
    testing: 'Тестирование',
    agents: 'AI-агенты',
    mcp: 'MCP',
    otel: 'Телеметрия',
    'omni-channel': 'Омниканальность',
    'discord-guide': 'Discord',
    esp32: 'ESP32',
  },
};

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
const crateFallbackCache = new Map<string, Promise<HoverEntry | null>>();

function loadHoverPayload(): Promise<HoverPayload | null> {
  if (!payloadPromise) {
    payloadPromise = fetch(`${SITE_BASE}/api-data/lsp-hover.json`)
      .then((res) => (res.ok ? (res.json() as Promise<HoverPayload>) : null))
      .catch(() => null);
  }
  return payloadPromise;
}

async function resolveEntry(symId: string): Promise<HoverEntry | null> {
  const payload = await loadHoverPayload();
  if (payload) {
    const direct = payload.entries[symId];
    if (direct) return direct;
    const aliased = payload.aliases?.[symId];
    if (aliased && payload.entries[aliased]) return payload.entries[aliased];
  }

  // Fallback for ad-hoc `relega-crate::ItemName` symbols not in the prebuilt course subset
  const m = symId.match(/^(relega(?:-[a-z0-9-]+)?)::([A-Za-z0-9_!]+)$/);
  if (!m) return null;
  const [, crateName, itemName] = m;
  const cacheKey = `${crateName}::${itemName}`;
  if (!crateFallbackCache.has(cacheKey)) {
    crateFallbackCache.set(
      cacheKey,
      fetch(`${SITE_BASE}/api-data/crates/${encodeURIComponent(crateName)}.json`)
        .then((res) => (res.ok ? res.json() : null))
        .then((crateData) => {
          if (!crateData?.items) return null;
          const it = crateData.items.find((x: { name: string }) => x.name === itemName);
          if (!it) return null;
          const modPath = it.module === 'root' ? '' : `::${it.module}`;
          return {
            kind: it.kind,
            name: it.name,
            path: `${crateName.replace(/-/g, '_')}${modPath}::${it.name}`,
            crate: crateName,
            module: it.module === 'root' ? '' : it.module,
            sig: it.sig,
            doc: it.summary || it.doc || '',
            members: (it.members || []).slice(0, 6),
            membersTotal: it.members?.length,
            file: it.file,
            line: it.line,
            apiCrate: crateName,
            apiItem: it.name,
          } as HoverEntry;
        })
        .catch(() => null),
    );
  }
  return crateFallbackCache.get(cacheKey)!;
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
  const title = GUIDE_TITLES[locale][docSlug] ?? docSlug;
  return {
    href: withBase(`${prefix}/docs/${docSlug}/`),
    label: `${COPY[locale].guidePrefix} ${title}`,
  };
}

export function mountLspHover(locale: Locale): void {
  if (mounted || typeof document === 'undefined') return;
  mounted = true;

  const t = COPY[locale];

  // Prefetch hover data smoothly when the browser is idle so first hover is instant
  if ('requestIdleCallback' in window) {
    (window as Window & { requestIdleCallback: (cb: () => void, opts?: { timeout: number }) => number })
      .requestIdleCallback(() => void loadHoverPayload(), { timeout: 1500 });
  } else {
    window.setTimeout(() => void loadHoverPayload(), 600);
  }

  const card = document.createElement('div');
  card.className = 'lsp-hover-card';
  card.setAttribute('role', 'tooltip');
  card.setAttribute('aria-hidden', 'true');
  card.hidden = true;
  document.body.appendChild(card);

  let activeAnchor: HTMLElement | null = null;
  let activeSymId: string | null = null;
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
    activeSymId = null;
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

    // Measure actual card height while hidden-opacity but laid out
    const cardRect = card.getBoundingClientRect();
    const cardW = cardRect.width || Math.min(460, vw - margin * 2);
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
    activeSymId = symId;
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

  // Close popover if user clicks anywhere outside the card & active symbol
  document.addEventListener('pointerdown', (ev) => {
    if (card.hidden) return;
    const target = ev.target instanceof Element ? ev.target : null;
    if (target && (card.contains(target) || target.closest('.relega-sym[data-sym]'))) return;
    hideCard();
  });
}
