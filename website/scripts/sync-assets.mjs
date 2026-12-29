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

// Clear previous dist/ and Astro content stores before Astro + Pagefind run so
// Expressive Code CSS hashes and post-build redirects never go stale across builds
rmSync(path.join(websiteDir, 'dist'), { recursive: true, force: true });
rmSync(path.join(websiteDir, '.astro'), { recursive: true, force: true });
rmSync(path.join(websiteDir, 'node_modules', '.astro'), { recursive: true, force: true });

console.log('Synced docs/diagrams and docs/assets into website/public/');
