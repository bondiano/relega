export type Locale = 'en' | 'ru';

export type LayerTrack = 'core' | 'channels' | 'runtime' | 'storage' | 'cluster';

export const SITE_BASE = '/relega';
export const GITHUB_REPO = 'https://github.com/bondiano/relega';

export function withBase(path: string): string {
  const clean = path.startsWith('/') ? path : `/${path}`;
  return `${SITE_BASE}${clean}`;
}

export function localeFromPath(pathname: string): Locale {
  const stripped = pathname.startsWith(SITE_BASE)
    ? pathname.slice(SITE_BASE.length) || '/'
    : pathname;
  return stripped === '/ru' || stripped.startsWith('/ru/') ? 'ru' : 'en';
}

export function alternateLocaleUrl(pathname: string, target: Locale): string {
  let rel = pathname.startsWith(SITE_BASE)
    ? pathname.slice(SITE_BASE.length) || '/'
    : pathname;
  if (!rel.startsWith('/')) rel = `/${rel}`;

  if (
    rel === '/404' ||
    rel === '/404/' ||
    rel === '/404.html' ||
    rel === '/ru/404' ||
    rel === '/ru/404/'
  ) {
    return target === 'ru' ? withBase('/ru/') : withBase('/');
  }

  const isCurrentlyRu = rel === '/ru' || rel.startsWith('/ru/');
  if (target === 'ru') {
    if (isCurrentlyRu) return withBase(rel);
    return withBase(rel === '/' ? '/ru/' : `/ru${rel}`);
  }
  if (!isCurrentlyRu) return withBase(rel);
  const enRel = rel === '/ru' || rel === '/ru/' ? '/' : rel.slice(3);
  return withBase(enRel || '/');
}

/** Only interactive pages share fragment identifiers across locales. */
export function syncLocaleHashLinks() {
  document.querySelectorAll<HTMLAnchorElement>('.relega-locale-switch a').forEach((link) => {
    link.hash = location.hash;
  });
}

export interface SectionMeta {
  id: string;
  layer: LayerTrack;
  code: string;
  en: string;
  ru: string;
  defaultOpen?: boolean;
}

/**
 * Documentation sections mapped onto the 5 industrial drafting layer pigments.
 * Keys match the group labels configured in astro.config.mjs.
 */
export const SECTION_TRACKS: SectionMeta[] = [
  {
    id: 'getting-started',
    layer: 'core',
    code: 'SEC-01',
    en: 'Getting Started',
    ru: 'Быстрый старт',
    defaultOpen: true,
  },
  {
    id: 'telegram',
    layer: 'channels',
    code: 'SEC-02',
    en: 'Building Telegram Bots',
    ru: 'Telegram-боты',
  },
  {
    id: 'advanced',
    layer: 'runtime',
    code: 'SEC-03',
    en: 'Advanced Guides',
    ru: 'Продвинутые руководства',
  },
  {
    id: 'discord-omni',
    layer: 'channels',
    code: 'SEC-04',
    en: 'Discord & Omni-Channel',
    ru: 'Discord и омниканальность',
  },
  {
    id: 'agents',
    layer: 'channels',
    code: 'SEC-05',
    en: 'AI Agents, MCP & Observability',
    ru: 'AI-агенты, MCP и наблюдаемость',
  },
  {
    id: 'testing-ops',
    layer: 'runtime',
    code: 'SEC-06',
    en: 'Testing & Production',
    ru: 'Тестирование и продакшен',
  },
  {
    id: 'beyond-telegram',
    layer: 'cluster',
    code: 'SEC-07',
    en: 'Beyond Telegram',
    ru: 'За пределами Telegram',
  },
  {
    id: 'migrations',
    layer: 'storage',
    code: 'SEC-08',
    en: 'Migrations & Landscape',
    ru: 'Миграции и обзор экосистемы',
  },
  {
    id: 'reference',
    layer: 'runtime',
    code: 'SEC-09',
    en: 'Reference & Internals',
    ru: 'Справочник и устройство проекта',
  },
];

export function trackForGroupLabel(label: string): SectionMeta {
  const found = SECTION_TRACKS.find((s) => s.en === label || s.ru === label);
  return found ?? SECTION_TRACKS[0];
}

export const UI_COPY = {
  en: {
    brandLabel: 'Relega home',
    navDocs: 'Docs',
    navAtlas: 'Architecture',
    navCourse: 'Courses',
    navApi: 'API',
    search: 'Search',
    searchPlaceholder: 'Search documentation…',
    themeToggle: 'Toggle color theme',
    quickStart: 'Quick Start',
    menu: 'Navigation',
    close: 'Close',
    langLabel: 'Language',
    docsIntroSection: 'Overview',
    zoomHint: 'Click diagram to inspect larger',
    footerTagline:
      'Typed Rust framework for stateful actors, double-entry transactional ledgers, Paxos clusters, and Telegram/Discord/LLM bots.',
    footerLinks: {
      docs: 'Documentation',
      atlas: 'Architecture',
      course: 'Courses',
      api: 'API Reference',
      examples: 'Examples',
      github: 'GitHub',
    },
    prev: 'Previous',
    next: 'Next',
    editPage: 'Edit on GitHub',
  },
  ru: {
    brandLabel: 'Relega, главная',
    navDocs: 'Документация',
    navAtlas: 'Архитектура',
    navCourse: 'Курсы',
    navApi: 'API',
    search: 'Поиск',
    searchPlaceholder: 'Поиск по документации…',
    themeToggle: 'Переключить тему',
    quickStart: 'Быстрый старт',
    menu: 'Навигация',
    close: 'Закрыть',
    langLabel: 'Язык',
    docsIntroSection: 'Введение',
    zoomHint: 'Нажмите на схему, чтобы открыть крупнее',
    footerTagline:
      'Типизированный Rust-фреймворк для stateful-акторов, транзакционных леджеров, Paxos-кластеров и ботов Telegram/Discord/LLM.',
    footerLinks: {
      docs: 'Документация',
      atlas: 'Архитектура',
      course: 'Курсы',
      api: 'Справочник API',
      examples: 'Примеры',
      github: 'GitHub',
    },
    prev: 'Назад',
    next: 'Далее',
    editPage: 'Редактировать на GitHub',
  },
} as const;
