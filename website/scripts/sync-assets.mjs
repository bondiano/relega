import { cpSync, existsSync, mkdirSync, rmSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const websiteDir = path.resolve(__dirname, '..');
const repoRoot = path.resolve(websiteDir, '..');
const publicDir = path.join(websiteDir, 'public');

function syncDir(srcRel, dstRel) {
  const src = path.join(repoRoot, srcRel);
  const dst = path.join(publicDir, dstRel);
  if (!existsSync(src)) {
    throw new Error(`Missing source asset directory: ${src}`);
  }
  rmSync(dst, { recursive: true, force: true });
  mkdirSync(path.dirname(dst), { recursive: true });
  cpSync(src, dst, { recursive: true });
}

syncDir('docs/diagrams', 'diagrams');
syncDir('docs/assets', 'assets');

// Clear previous dist/ before Astro + Pagefind run so stale post-build redirects are never indexed
rmSync(path.join(websiteDir, 'dist'), { recursive: true, force: true });

console.log('Synced docs/diagrams and docs/assets into website/public/');
