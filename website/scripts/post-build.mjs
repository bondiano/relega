import { mkdirSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const distDir = path.resolve(__dirname, '..', 'dist');
const BASE = '/relega';

const LEGACY_SLUGS = [
  'bot-api-10.5',
  'dsl',
  'router',
  'client',
  'replies',
  'scenes',
  'flows',
  'dialogs',
  'dependency-injection',
  'storage',
  'telegram-guide',
  'discord-guide',
  'discord-dsl',
  'omni-channel',
  'testing',
  'operations',
  'portable-agents',
  'architecture',
  'messaging',
  'cluster',
  'esp32',
  'migration-from-teloxide',
  'migration-from-aiogram',
  'migration-from-telega',
  'rust-telegram-bots',
  'dx',
  'llm-guide',
];

function redirectHtml(targetPath, title) {
  const safeTarget = targetPath.replace(/"/g, '&quot;');
  const hashSuffix = targetPath.includes('#') ? '' : ' + location.hash';
  return `<!doctype html>
<html lang="en">
<head>
  <meta charset="utf-8">
  <title>Redirecting — ${title}</title>
  <meta name="robots" content="noindex">
  <link rel="canonical" href="https://bondiano.github.io${safeTarget}">
  <meta http-equiv="refresh" content="0; url=${safeTarget}">
  <script>location.replace(${JSON.stringify(targetPath)}${hashSuffix});</script>
</head>
<body>
  <p>Redirecting to <a href="${safeTarget}">${safeTarget}</a>…</p>
</body>
</html>
`;
}

function writeRedirect(relFile, targetPath, title) {
  const fullPath = path.join(distDir, relFile);
  mkdirSync(path.dirname(fullPath), { recursive: true });
  writeFileSync(fullPath, redirectHtml(targetPath, title), 'utf8');
}

let count = 0;

for (const slug of LEGACY_SLUGS) {
  writeRedirect(`${slug}.html`, `${BASE}/docs/${slug}/`, slug);
  writeRedirect(`ru/${slug}.html`, `${BASE}/ru/docs/${slug}/`, slug);
  count += 2;
}

// Legacy subdirectory chapter indexes from mdBook & legacy rustdoc entry URL
writeRedirect('diagrams/index.html', `${BASE}/docs/diagrams/`, 'Diagrams');
writeRedirect('ru/diagrams/index.html', `${BASE}/ru/docs/diagrams/`, 'Диаграммы');
writeRedirect('decisions/index.html', `${BASE}/docs/decisions/`, 'Decisions');
writeRedirect('ru/decisions/index.html', `${BASE}/ru/docs/decisions/`, 'Архитектурные решения');
writeRedirect('api/relega/index.html', `${BASE}/api/#crate/relega`, 'API Reference — relega');
count += 5;

// Write .nojekyll so GitHub Pages serves _astro/, _pagefind/, and rustdoc assets verbatim
writeFileSync(path.join(distDir, '.nojekyll'), '', 'utf8');

console.log(`Generated ${count} legacy HTML redirects and .nojekyll in website/dist/`);
