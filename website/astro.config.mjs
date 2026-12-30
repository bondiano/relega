import { defineConfig } from 'astro/config';
import { satteri } from '@astrojs/markdown-satteri';
import starlight from '@astrojs/starlight';
import { satteriRelegaSymbolsPlugin } from './src/lib/rehype-relega-symbols.mjs';
import { relegaDarkTheme, relegaLightTheme } from './src/lib/shiki-themes';

export default defineConfig({
  site: 'https://bondiano.github.io',
  base: '/relega',
  trailingSlash: 'always',
  integrations: [
    starlight({
      title: {
        en: 'Relega',
        ru: 'Relega',
      },
      description:
        'Typed Rust framework for stateful actors, transactional ledgers, Paxos clusters, and Telegram, Discord, and Omni-Channel systems.',
      favicon: '/favicon.svg',
      defaultLocale: 'root',
      locales: {
        root: {
          label: 'English',
          lang: 'en',
        },
        ru: {
          label: 'Русский',
          lang: 'ru',
        },
      },
      editLink: {
        baseUrl: 'https://github.com/bondiano/relega/edit/main/website/',
      },
      customCss: [
        './src/styles/tokens.css',
        './src/styles/header.css',
        './src/styles/starlight.css',
        './src/styles/lsp-hover.css',
      ],
      expressiveCode: {
        themes: [relegaLightTheme, relegaDarkTheme],
        themeCssSelector: (theme) =>
          theme.type === 'dark' ? '[data-theme="dark"]' : '[data-theme="light"]',
        styleOverrides: {
          borderRadius: '6px',
          borderWidth: '1px',
          borderColor: 'var(--relega-code-border)',
          codeFontFamily: 'var(--relega-font-mono)',
          codeFontSize: '0.885rem',
          codeLineHeight: '1.62',
          codePaddingBlock: '1rem',
          codePaddingInline: '1.2rem',
          frames: {
            frameBoxShadowCssValue: 'none',
            editorTabBarBackground: 'var(--relega-surface)',
            editorTabBarBorderBottomColor: 'var(--relega-code-border)',
            editorActiveTabBackground: 'var(--relega-code-bg)',
            editorActiveTabForeground: 'var(--relega-text)',
            editorActiveTabIndicatorTopColor: 'var(--relega-accent)',
            terminalBackground: 'var(--relega-code-bg)',
            terminalTitlebarBackground: 'var(--relega-surface)',
            terminalTitlebarBorderBottomColor: 'var(--relega-code-border)',
            tooltipSuccessBackground: 'var(--relega-layer-core)',
            tooltipSuccessForeground: '#ffffff',
          },
        },
      },
      head: [
        {
          tag: 'meta',
          attrs: { name: 'color-scheme', content: 'light dark' },
        },
        {
          tag: 'meta',
          attrs: {
            property: 'og:image',
            content: 'https://bondiano.github.io/relega/social-preview.png',
          },
        },
        {
          tag: 'meta',
          attrs: { property: 'og:image:width', content: '1280' },
        },
        {
          tag: 'meta',
          attrs: { property: 'og:image:height', content: '640' },
        },
        {
          tag: 'meta',
          attrs: { name: 'twitter:card', content: 'summary_large_image' },
        },
        {
          tag: 'meta',
          attrs: {
            name: 'twitter:image',
            content: 'https://bondiano.github.io/relega/social-preview.png',
          },
        },
      ],
      components: {
        ThemeProvider: './src/components/starlight/ThemeProvider.astro',
        Header: './src/components/starlight/Header.astro',
        Sidebar: './src/components/starlight/Sidebar.astro',
        PageTitle: './src/components/starlight/PageTitle.astro',
        Pagination: './src/components/starlight/Pagination.astro',
        Footer: './src/components/starlight/Footer.astro',
        ThemeSelect: './src/components/starlight/Empty.astro',
        LanguageSelect: './src/components/starlight/Empty.astro',
      },
      sidebar: [
        {
          label: 'Introduction',
          translations: { ru: 'Введение' },
          slug: 'docs',
        },
        {
          label: 'Getting Started',
          translations: { ru: 'Быстрый старт' },
          items: [
            { slug: 'docs/bot-api-10.5' },
            { slug: 'docs/dsl' },
          ],
        },
        {
          label: 'Building Telegram Bots',
          translations: { ru: 'Telegram-боты' },
          collapsed: true,
          items: [
            { slug: 'docs/router' },
            { slug: 'docs/client' },
            { slug: 'docs/replies' },
            { slug: 'docs/scenes' },
            { slug: 'docs/flows' },
            { slug: 'docs/dialogs' },
            { slug: 'docs/dependency-injection' },
            { slug: 'docs/storage' },
            { slug: 'docs/telegram-guide' },
          ],
        },
        {
          label: 'Advanced Guides',
          translations: { ru: 'Продвинутые руководства' },
          collapsed: true,
          items: [
            { slug: 'docs/structuring' },
            { slug: 'docs/scaling' },
            { slug: 'docs/reliability' },
            { slug: 'docs/flood-limits' },
            { slug: 'docs/transformers' },
            { slug: 'docs/telegram-business' },
            { slug: 'docs/proxy' },
            { slug: 'docs/deployment-checklist' },
          ],
        },
        {
          label: 'Discord & Omni-Channel',
          translations: { ru: 'Discord и омниканальность' },
          collapsed: true,
          items: [
            { slug: 'docs/discord-guide' },
            { slug: 'docs/discord-dsl' },
            { slug: 'docs/omni-channel' },
          ],
        },
        {
          label: 'AI Agents, MCP & Observability',
          translations: { ru: 'AI-агенты, MCP и наблюдаемость' },
          collapsed: true,
          items: [
            { slug: 'docs/agents' },
            { slug: 'docs/mcp' },
            { slug: 'docs/protocols' },
            { slug: 'docs/voice' },
            { slug: 'docs/otel' },
          ],
        },
        {
          label: 'Testing & Production',
          translations: { ru: 'Тестирование и продакшен' },
          collapsed: true,
          items: [
            { slug: 'docs/testing' },
            { slug: 'docs/benchmarks' },
            { slug: 'docs/operations' },
          ],
        },
        {
          label: 'Beyond Telegram',
          translations: { ru: 'За пределами Telegram' },
          collapsed: true,
          items: [
            { slug: 'docs/portable-agents' },
            { slug: 'docs/architecture' },
            { slug: 'docs/messaging' },
            { slug: 'docs/cluster' },
            { slug: 'docs/esp32' },
          ],
        },
        {
          label: 'Migrations & Landscape',
          translations: { ru: 'Миграции и обзор экосистемы' },
          collapsed: true,
          items: [
            { slug: 'docs/migration-from-teloxide' },
            { slug: 'docs/migration-from-aiogram' },
            { slug: 'docs/migration-from-grammy' },
            { slug: 'docs/migration-from-telega' },
            { slug: 'docs/migration-from-serenity' },
            { slug: 'docs/migration-from-discordjs' },
            { slug: 'docs/rust-telegram-bots' },
          ],
        },
        {
          label: 'Reference & Internals',
          translations: { ru: 'Справочник и устройство проекта' },
          collapsed: true,
          items: [
            { slug: 'docs/dx' },
            { slug: 'docs/diagrams' },
            { slug: 'docs/decisions' },
            { slug: 'docs/llm-guide' },
          ],
        },
      ],
    }),
  ],
  markdown: {
    processor: satteri({
      hastPlugins: [satteriRelegaSymbolsPlugin()],
    }),
    shikiConfig: {
      themes: {
        light: relegaLightTheme,
        dark: relegaDarkTheme,
      },
    },
  },
});
