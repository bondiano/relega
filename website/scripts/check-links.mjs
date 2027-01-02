import { existsSync, readdirSync, readFileSync, statSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const distDir = path.resolve(__dirname, '..', 'dist');
const BASE = '/relega';

if (!existsSync(distDir)) {
  console.error(`website/dist not found at ${distDir}; run \`bun run build\` first.`);
  process.exit(1);
}

function walkHtml(dir, out = []) {
  for (const entry of readdirSync(dir)) {
    const full = path.join(dir, entry);
    const st = statSync(full);
    if (st.isDirectory()) {
      walkHtml(full, out);
    } else if (entry.endsWith('.html')) {
      out.push(full);
    }
  }
  return out;
}

function resolveDistPath(urlPath) {
  let rel = urlPath;
  if (rel === BASE || rel === `${BASE}/`) {
    return path.join(distDir, 'index.html');
  }
  if (rel.startsWith(`${BASE}/`)) {
    rel = rel.slice(BASE.length + 1);
  } else if (rel.startsWith('/')) {
    rel = rel.slice(1);
  }
  const direct = path.join(distDir, rel);
  if (existsSync(direct) && statSync(direct).isFile()) {
    return direct;
  }
  const indexCandidate = path.join(distDir, rel, 'index.html');
  if (existsSync(indexCandidate) && statSync(indexCandidate).isFile()) {
    return indexCandidate;
  }
  return null;
}

const htmlFiles = walkHtml(distDir);
const idCache = new Map();

function getIds(filePath) {
  if (!idCache.has(filePath)) {
    const content = readFileSync(filePath, 'utf8');
    const ids = new Set();
    for (const m of content.matchAll(/\bid=["']([^"']+)["']/g)) {
      ids.add(m[1]);
    }
    idCache.set(filePath, ids);
  }
  return idCache.get(filePath);
}

const checked = { en: 0, ru: 0 };
const broken = [];

for (const file of htmlFiles) {
  const relFile = path.relative(distDir, file);
  const locale = relFile.startsWith('ru/') || relFile === 'ru.html' ? 'ru' : 'en';
  const html = readFileSync(file, 'utf8');

  for (const m of html.matchAll(/<a\b[^>]*\bhref=["']([^"']+)["']/g)) {
    const href = m[1].trim();
    if (
      !href ||
      href.startsWith('http://') ||
      href.startsWith('https://') ||
      href.startsWith('mailto:') ||
      href.startsWith('tel:') ||
      href.startsWith('javascript:')
    ) {
      continue;
    }
    // Skip dynamic client-rendered SPA hash routes (e.g. /api/#crate/..., /atlas/#layer/..., /course/.../#echo).
    const [rawPath, rawHash] = href.split('#');
    let targetFile = file;
    if (rawPath) {
      // Only check root-relative links under /relega/ or relative paths without query strings.
      const cleanPath = rawPath.split('?')[0];
      if (!cleanPath.startsWith(`${BASE}/`) && cleanPath !== BASE) {
        continue;
      }
      targetFile = resolveDistPath(cleanPath);
      if (!targetFile) {
        broken.push({ source: relFile, href, reason: 'missing target file' });
        continue;
      }
    }
    checked[locale] += 1;

    if (
      rawHash &&
      !rawHash.includes('/') &&
      targetFile.endsWith('.html') &&
      !targetFile.includes('/course/') &&
      !targetFile.includes('/atlas/') &&
      !targetFile.includes('/api/')
    ) {
      const decodedHash = decodeURIComponent(rawHash);
      const ids = getIds(targetFile);
      if (!ids.has(rawHash) && !ids.has(decodedHash)) {
        broken.push({
          source: relFile,
          href,
          reason: `missing anchor #${decodedHash} in ${path.relative(distDir, targetFile)}`,
        });
      }
    }
  }
}

// Verify both EN and RU landings and docs index exist and include the R08 quickstarts section.
for (const required of ['index.html', 'ru/index.html', 'docs/index.html', 'ru/docs/index.html']) {
  const full = path.join(distDir, required);
  if (!existsSync(full)) {
    broken.push({ source: required, href: required, reason: 'required page missing from dist' });
  }
}

for (const landing of ['index.html', 'ru/index.html']) {
  const ids = getIds(path.join(distDir, landing));
  if (!ids.has('quickstarts')) {
    broken.push({ source: landing, href: '#quickstarts', reason: 'missing #quickstarts section' });
  }
}

if (broken.length > 0) {
  console.error(`Link check FAILED (${broken.length} issue(s)):`);
  for (const item of broken.slice(0, 40)) {
    console.error(`  - [${item.source}] ${item.href} -> ${item.reason}`);
  }
  process.exit(1);
}

console.log(
  `Website EN/RU link check OK (${htmlFiles.length} HTML files, ${checked.en} EN links, ${checked.ru} RU links verified).`
);
