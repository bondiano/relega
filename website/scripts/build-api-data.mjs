/**
 * Relega Workspace Rust API Reference Extractor
 *
 * Parses all workspace crates (root `relega` facade + every crate in `crates/*`)
 * directly from Cargo.toml and Rust source files (`src/**\/*.rs`), emitting static
 * JSON payloads into `website/public/api-data/` for Relega's native Braun/Ulm API
 * documentation explorer (`/api/` and `/ru/api/`).
 *
 * Runs deterministically on stable Rust / Bun with zero nightly dependency.
 */

import { existsSync, mkdirSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const websiteDir = path.resolve(__dirname, '..');
const repoRoot = path.resolve(websiteDir, '..');
const outDir = path.join(websiteDir, 'public', 'api-data');
const cratesOutDir = path.join(outDir, 'crates');

const LAYER_GROUPS = [
  {
    id: 'core',
    layer: 'core',
    labelEn: 'Facade & Core',
    labelRu: 'Фасад и ядро',
    match: (name) =>
      ['relega', 'relega-core', 'relega-macros', 'relega-flow', 'relega-i18n'].includes(name),
  },
  {
    id: 'telegram',
    layer: 'channels',
    labelEn: 'Telegram Stack',
    labelRu: 'Стек Telegram',
    match: (name) => name.startsWith('relega-telegram-'),
  },
  {
    id: 'discord',
    layer: 'channels',
    labelEn: 'Discord Stack',
    labelRu: 'Стек Discord',
    match: (name) => name === 'relega-discord' || name.startsWith('relega-discord-'),
  },
  {
    id: 'runtime',
    layer: 'runtime',
    labelEn: 'Omni, Agents & Runtime',
    labelRu: 'Omni, агенты и рантайм',
    match: (name) =>
      [
        'relega-omni',
        'relega-agent',
        'relega-mcp',
        'relega-tokio',
        'relega-axum',
        'relega-otel',
        'relega-inspect',
        'relega-observer',
        'relega-testing',
        'relega-device',
      ].includes(name),
  },
  {
    id: 'cluster',
    layer: 'cluster',
    labelEn: 'Storage & Paxos Cluster',
    labelRu: 'Хранилища и кластер Paxos',
    match: (name) =>
      [
        'relega-storage',
        'relega-sqlite',
        'relega-postgres',
        'relega-redis',
        'relega-cluster',
        'relega-cluster-net',
        'relega-cluster-telegram',
        'relega-cluster-discord',
      ].includes(name),
  },
];

function groupForCrate(name) {
  for (const g of LAYER_GROUPS) {
    if (g.match(name)) return g;
  }
  return LAYER_GROUPS[3];
}

function parseCargoToml(tomlText, fallbackVersion = '0.1.0') {
  const lines = tomlText.split('\n');
  let section = '';
  let name = '';
  let version = fallbackVersion;
  let description = '';
  const features = [];
  const workspaceDeps = new Set();

  for (let i = 0; i < lines.length; i++) {
    const raw = lines[i];
    const line = raw.trim();
    if (!line || line.startsWith('#')) continue;

    const secMatch = line.match(/^\[([^\]]+)\]$/);
    if (secMatch) {
      section = secMatch[1].trim();
      continue;
    }

    if (section === 'package') {
      const mName = line.match(/^name\s*=\s*"([^"]+)"/);
      if (mName) name = mName[1];
      const mVer = line.match(/^version\s*=\s*"([^"]+)"/);
      if (mVer) version = mVer[1];
      const mDesc = line.match(/^description\s*=\s*"([^"]+)"/);
      if (mDesc) description = mDesc[1];
    } else if (section === 'features') {
      const mFeat = line.match(/^([a-zA-Z0-9_-]+)\s*=/);
      if (mFeat) features.push(mFeat[1]);
    } else if (section === 'dependencies' || section.endsWith('.dependencies')) {
      const mDep = line.match(/^(relega(?:-[a-z0-9-]+)?)(?:\.workspace)?\s*=/);
      if (mDep) workspaceDeps.add(mDep[1]);
    }
  }

  return {
    name,
    version,
    description,
    features,
    workspaceDeps: Array.from(workspaceDeps).sort(),
  };
}

function cleanDocLines(docLines) {
  if (!docLines.length) return '';
  return docLines
    .map((l) => l.replace(/^\s*\/\/[\/!]\s?/, ''))
    .join('\n')
    .trim();
}

function firstSummaryLine(doc) {
  if (!doc) return '';
  const lines = doc.split('\n');
  const para = [];
  for (const l of lines) {
    const t = l.trim();
    if (!t) {
      if (para.length) break;
      continue;
    }
    if (t.startsWith('#') || t.startsWith('```')) {
      if (para.length) break;
      continue;
    }
    para.push(t);
    if (para.join(' ').length > 170) break;
  }
  const joined = para.join(' ').replace(/\s+/g, ' ').trim();
  return joined.length > 180 ? `${joined.slice(0, 177)}…` : joined;
}

function extractInnerModuleDoc(source) {
  const lines = source.split('\n');
  const docLines = [];
  let started = false;
  for (const line of lines) {
    const t = line.trim();
    if (t.startsWith('//!')) {
      started = true;
      docLines.push(t);
    } else if (!started && (t === '' || t.startsWith('//') || t.startsWith('#!['))) {
      continue;
    } else if (started && t === '') {
      docLines.push('');
    } else {
      break;
    }
  }
  return cleanDocLines(docLines);
}

/**
 * Strip `#[cfg(test)]` blocks cleanly by tracking brace depth so test helpers never pollute public API.
 */
function stripTestBlocks(lines) {
  const keep = new Array(lines.length).fill(true);
  let i = 0;
  while (i < lines.length) {
    if (/^\s*#\[cfg\(\s*test\s*\)\]/.test(lines[i])) {
      keep[i] = false;
      i++;
      // Skip following attributes / blank lines until item
      while (i < lines.length && (/^\s*#\[/.test(lines[i]) || /^\s*$/.test(lines[i]))) {
        keep[i] = false;
        i++;
      }
      if (i >= lines.length) break;
      // Track braces until balanced (or semicolon for `mod tests;`)
      let depth = 0;
      let sawBrace = false;
      while (i < lines.length) {
        const line = lines[i];
        keep[i] = false;
        for (const ch of line) {
          if (ch === '{') {
            depth++;
            sawBrace = true;
          } else if (ch === '}') {
            depth--;
          }
        }
        i++;
        if (sawBrace && depth <= 0) break;
        if (!sawBrace && /;\s*$/.test(line)) break;
      }
      continue;
    }
    i++;
  }
  return keep;
}

function collectBlock(lines, startIdx, maxLines = 120) {
  const out = [];
  let depth = 0;
  let sawOpen = false;
  for (let i = startIdx; i < Math.min(lines.length, startIdx + maxLines); i++) {
    const line = lines[i];
    out.push(line);
    // Count braces ignoring simple strings/comments heuristically
    const stripped = line.replace(/"(?:\\.|[^"\\])*"/g, '""').replace(/\/\/.*$/, '');
    for (const ch of stripped) {
      if (ch === '{') {
        depth++;
        sawOpen = true;
      } else if (ch === '}') {
        depth--;
      }
    }
    if (sawOpen && depth <= 0) break;
    if (!sawOpen && /;\s*$/.test(stripped)) break;
  }
  return out;
}

function collectSignature(lines, startIdx, stopAtBrace = true) {
  const parts = [];
  for (let i = startIdx; i < Math.min(lines.length, startIdx + 18); i++) {
    const line = lines[i].replace(/\/\/.*$/, '').trim();
    if (!line) continue;
    if (stopAtBrace) {
      const braceIdx = line.indexOf('{');
      if (braceIdx !== -1) {
        const head = line.slice(0, braceIdx).trim();
        if (head) parts.push(head);
        break;
      }
    }
    parts.push(line);
    if (line.endsWith(';')) break;
  }
  return parts.join(' ').replace(/\s+/g, ' ').replace(/\s*,\s*/g, ', ').trim();
}

function parseStructMembers(blockLines) {
  const members = [];
  let docBuf = [];
  for (let i = 1; i < blockLines.length - 1; i++) {
    const raw = blockLines[i];
    const t = raw.trim();
    if (t.startsWith('///')) {
      docBuf.push(t);
      continue;
    }
    if (t.startsWith('#[')) continue;
    if (!t) {
      docBuf = [];
      continue;
    }
    const m = t.match(/^pub(?:\([^)]*\))?\s+([a-zA-Z0-9_]+)\s*:\s*(.+?),?\s*$/);
    if (m) {
      members.push({
        name: m[1],
        sig: `${m[1]}: ${m[2].replace(/,\s*$/, '')}`,
        doc: firstSummaryLine(cleanDocLines(docBuf)),
      });
    }
    docBuf = [];
  }
  return members.slice(0, 60);
}

function parseEnumVariants(blockLines) {
  const members = [];
  let docBuf = [];
  let nested = 0;
  for (let i = 1; i < blockLines.length - 1; i++) {
    const raw = blockLines[i];
    const t = raw.trim();
    if (nested > 0) {
      for (const ch of t) {
        if (ch === '{') nested++;
        else if (ch === '}') nested--;
      }
      continue;
    }
    if (t.startsWith('///')) {
      docBuf.push(t);
      continue;
    }
    if (t.startsWith('#[') || t.startsWith('//')) continue;
    if (!t) {
      docBuf = [];
      continue;
    }
    const m = t.match(/^([A-Z][a-zA-Z0-9_]*)(.*)$/);
    if (m) {
      const rest = m[2].replace(/,\s*$/, '').trim();
      const opensBrace = rest.includes('{') && !rest.includes('}');
      if (opensBrace) {
        for (const ch of rest) {
          if (ch === '{') nested++;
          else if (ch === '}') nested--;
        }
      }
      members.push({
        name: m[1],
        sig: opensBrace ? `${m[1]} { … }` : `${m[1]}${rest}`,
        doc: firstSummaryLine(cleanDocLines(docBuf)),
      });
    }
    docBuf = [];
  }
  return members.slice(0, 80);
}

function parseTraitMethods(blockLines) {
  const members = [];
  let docBuf = [];
  let innerDepth = 0;
  for (let i = 1; i < blockLines.length - 1; i++) {
    const t = blockLines[i].trim();
    if (innerDepth > 0) {
      const clean = t.replace(/"(?:\\.|[^"\\])*"/g, '""').replace(/\/\/.*$/, '');
      for (const ch of clean) {
        if (ch === '{') innerDepth++;
        else if (ch === '}') innerDepth--;
      }
      continue;
    }
    if (t.startsWith('///')) {
      docBuf.push(t);
      continue;
    }
    if (t.startsWith('#[') || t.startsWith('//') || !t) {
      if (!t) docBuf = [];
      continue;
    }
    const mType = t.match(/^type\s+([A-Z][a-zA-Z0-9_]*)/);
    if (mType) {
      members.push({
        name: mType[1],
        sig: t.replace(/;\s*$/, ''),
        doc: firstSummaryLine(cleanDocLines(docBuf)),
      });
      docBuf = [];
      continue;
    }
    const mFn = t.match(/^(?:async\s+|const\s+|unsafe\s+)*fn\s+([a-zA-Z0-9_]+)/);
    if (mFn) {
      const sig = collectSignature(blockLines, i, true).replace(/;\s*$/, '');
      members.push({
        name: mFn[1],
        sig,
        doc: firstSummaryLine(cleanDocLines(docBuf)),
      });
      docBuf = [];
      // Skip default method body if it has `{`
      let j = i;
      while (j < blockLines.length - 1) {
        const clean = blockLines[j].replace(/"(?:\\.|[^"\\])*"/g, '""').replace(/\/\/.*$/, '');
        for (const ch of clean) {
          if (ch === '{') innerDepth++;
          else if (ch === '}') innerDepth--;
        }
        if (innerDepth > 0 || clean.includes(';')) break;
        j++;
      }
      i = j;
      continue;
    }
    docBuf = [];
  }
  return members.slice(0, 60);
}

function parseRustFile(absPath, relPath, moduleName) {
  const source = readFileSync(absPath, 'utf8');
  const lines = source.split('\n');
  const keep = stripTestBlocks(lines);
  const modDoc = extractInnerModuleDoc(source);

  const items = [];
  const reexports = [];
  const implMethods = new Map(); // TypeName -> Method[]

  let braceDepth = 0;
  let docBuf = [];
  let cfgBuf = [];
  let isMacroExport = false;
  let procMacroKind = null;
  let inBlockComment = false;

  for (let i = 0; i < lines.length; i++) {
    if (!keep[i]) continue;
    const raw = lines[i];
    const t = raw.trim();

    if (inBlockComment) {
      if (t.includes('*/')) inBlockComment = false;
      continue;
    }
    if (t.startsWith('/*') && !t.includes('*/')) {
      inBlockComment = true;
      continue;
    }

    if (braceDepth === 0) {
      if (t.startsWith('///')) {
        docBuf.push(t);
        continue;
      }
      if (t.startsWith('#[')) {
        const mCfg = t.match(/^#\[cfg\((.+)\)\]$/);
        if (mCfg) cfgBuf.push(mCfg[1]);
        if (/^#\[macro_export\]/.test(t)) isMacroExport = true;
        const mProc = t.match(/^#\[(proc_macro(?:_derive|_attribute)?)\b/);
        if (mProc) procMacroKind = mProc[1];
        continue;
      }
      if (!t || t.startsWith('//!') || t.startsWith('//')) {
        if (!t) {
          docBuf = [];
          cfgBuf = [];
          isMacroExport = false;
          procMacroKind = null;
        }
        continue;
      }

      // Top-level pub use re-export (keep concise)
      if (/^pub\s+use\s+/.test(t)) {
        const reexp = collectSignature(lines, i, false);
        reexports.push({
          sig: reexp,
          cfg: cfgBuf.join(' && ') || undefined,
          line: i + 1,
        });
        docBuf = [];
        cfgBuf = [];
        isMacroExport = false;
        procMacroKind = null;
      }
      // Inherent impl block (`impl<...> TypeName<...> { ... }`, excluding `impl Trait for Type`)
      else if (/^impl(?:\s*<[^>]*>)?\s+/.test(t)) {
        const sig = collectSignature(lines, i, true);
        if (!/\s+for\s+/.test(sig)) {
          const mTarget = sig.match(/impl(?:\s*<.*>)?\s+(?:[a-zA-Z0-9_]+::)*([A-Z][a-zA-Z0-9_]*)/);
          if (mTarget) {
            const typeName = mTarget[1];
            const block = collectBlock(lines, i, 350);
            const methods = [];
            let mDoc = [];
            let mDepth = 0;
            for (let k = 1; k < block.length - 1; k++) {
              const mt = block[k].trim();
              if (mDepth > 0) {
                const cl = mt.replace(/"(?:\\.|[^"\\])*"/g, '""').replace(/\/\/.*$/, '');
                for (const ch of cl) {
                  if (ch === '{') mDepth++;
                  else if (ch === '}') mDepth--;
                }
                continue;
              }
              if (mt.startsWith('///')) {
                mDoc.push(mt);
                continue;
              }
              if (mt.startsWith('#[') || mt.startsWith('//') || !mt) {
                if (!mt) mDoc = [];
                continue;
              }
              const mFn = mt.match(/^pub\s+(?:(?:async|const|unsafe)\s+)*fn\s+([a-zA-Z0-9_]+)/);
              if (mFn) {
                const fnSig = collectSignature(block, k, true);
                methods.push({
                  name: mFn[1],
                  sig: fnSig,
                  doc: firstSummaryLine(cleanDocLines(mDoc)),
                  line: i + k + 1,
                });
                mDoc = [];
                let j = k;
                while (j < block.length - 1) {
                  const cl = block[j].replace(/"(?:\\.|[^"\\])*"/g, '""').replace(/\/\/.*$/, '');
                  for (const ch of cl) {
                    if (ch === '{') mDepth++;
                    else if (ch === '}') mDepth--;
                  }
                  if (mDepth > 0) break;
                  j++;
                }
                k = j;
                continue;
              }
              mDoc = [];
            }
            if (methods.length) {
              const existing = implMethods.get(typeName) ?? [];
              implMethods.set(typeName, existing.concat(methods));
            }
          }
        }
        docBuf = [];
        cfgBuf = [];
        isMacroExport = false;
        procMacroKind = null;
      }
      // Macro rules with #[macro_export]
      else if (isMacroExport && /^macro_rules!\s+([a-zA-Z0-9_]+)/.test(t)) {
        const m = t.match(/^macro_rules!\s+([a-zA-Z0-9_]+)/);
        const doc = cleanDocLines(docBuf);
        items.push({
          kind: 'macro',
          name: `${m[1]}!`,
          module: moduleName,
          sig: `macro_rules! ${m[1]}`,
          cfg: cfgBuf.join(' && ') || undefined,
          doc,
          summary: firstSummaryLine(doc),
          file: relPath,
          line: i + 1,
        });
        docBuf = [];
        cfgBuf = [];
        isMacroExport = false;
        procMacroKind = null;
      }
      // Public items: struct, enum, trait, fn, type, const, static, proc_macro
      else if (/^pub\s+(?!\(|use\b|mod\b)/.test(t)) {
        const doc = cleanDocLines(docBuf);
        const cfg = cfgBuf.join(' && ') || undefined;

        let kind = null;
        let name = null;
        let sig = '';
        let members = undefined;

        const mStruct = t.match(/^pub\s+struct\s+([A-Za-z0-9_]+)/);
        const mEnum = t.match(/^pub\s+enum\s+([A-Za-z0-9_]+)/);
        const mTrait = t.match(/^pub\s+(?:unsafe\s+)?trait\s+([A-Za-z0-9_]+)/);
        const mFn = t.match(/^pub\s+(?:(?:async|const|unsafe)\s+)*fn\s+([A-Za-z0-9_]+)/);
        const mType = t.match(/^pub\s+type\s+([A-Za-z0-9_]+)/);
        const mConst = t.match(/^pub\s+(?:const|static)\s+([A-Za-z0-9_]+)/);

        if (procMacroKind && mFn) {
          kind = 'macro';
          name = procMacroKind === 'proc_macro_derive' ? `#[derive(${mFn[1]})]` : `${mFn[1]}!`;
          sig = `#[${procMacroKind}] ${collectSignature(lines, i, true)}`;
        } else if (mStruct) {
          kind = 'struct';
          name = mStruct[1];
          sig = collectSignature(lines, i, true);
          const block = collectBlock(lines, i, 120);
          if (block[0]?.includes('{') || block.some((l) => l.includes('{'))) {
            const parsed = parseStructMembers(block);
            if (parsed.length) members = parsed;
          }
        } else if (mEnum) {
          kind = 'enum';
          name = mEnum[1];
          sig = collectSignature(lines, i, true);
          const block = collectBlock(lines, i, 140);
          const parsed = parseEnumVariants(block);
          if (parsed.length) members = parsed;
        } else if (mTrait) {
          kind = 'trait';
          name = mTrait[1];
          sig = collectSignature(lines, i, true);
          const block = collectBlock(lines, i, 180);
          const parsed = parseTraitMethods(block);
          if (parsed.length) members = parsed;
        } else if (mFn) {
          kind = 'fn';
          name = mFn[1];
          sig = collectSignature(lines, i, true);
        } else if (mType) {
          kind = 'type';
          name = mType[1];
          sig = collectSignature(lines, i, false);
        } else if (mConst) {
          kind = 'const';
          name = mConst[1];
          sig = collectSignature(lines, i, false).replace(/\s*=\s*.+$/, '');
        }

        if (kind && name) {
          items.push({
            kind,
            name,
            module: moduleName,
            sig,
            cfg,
            doc,
            summary: firstSummaryLine(doc),
            members,
            file: relPath,
            line: i + 1,
          });
        }

        docBuf = [];
        cfgBuf = [];
        isMacroExport = false;
        procMacroKind = null;
      } else {
        docBuf = [];
        cfgBuf = [];
        isMacroExport = false;
        procMacroKind = null;
      }
    }

    // Update top-level brace depth
    const cleaned = raw.replace(/"(?:\\.|[^"\\])*"/g, '""').replace(/\/\/.*$/, '');
    for (const ch of cleaned) {
      if (ch === '{') braceDepth++;
      else if (ch === '}') braceDepth = Math.max(0, braceDepth - 1);
    }
  }

  return { modDoc, items, reexports, implMethods };
}

function walkRsFiles(dir, baseDir, out = []) {
  for (const entry of readdirSync(dir, { withFileTypes: true })) {
    const full = path.join(dir, entry.name);
    if (entry.isDirectory()) {
      if (entry.name === 'tests' || entry.name === 'benches') continue;
      walkRsFiles(full, baseDir, out);
    } else if (entry.name.endsWith('.rs')) {
      const relFromSrc = path.relative(baseDir, full);
      out.push({ absPath: full, relFromSrc });
    }
  }
  return out;
}

function moduleNameFromRel(relFromSrc) {
  const norm = relFromSrc.replace(/\\/g, '/');
  if (norm === 'lib.rs' || norm === 'main.rs') return 'root';
  return norm
    .replace(/\/mod\.rs$/, '')
    .replace(/\.rs$/, '')
    .replace(/\//g, '::');
}

function discoverWorkspaceCrates() {
  const list = [];
  // 1. Root facade crate `relega`
  if (existsSync(path.join(repoRoot, 'Cargo.toml')) && existsSync(path.join(repoRoot, 'src'))) {
    list.push({ dir: repoRoot, relDir: '' });
  }
  // 2. All crates under `crates/*`
  const cratesRoot = path.join(repoRoot, 'crates');
  if (existsSync(cratesRoot)) {
    for (const entry of readdirSync(cratesRoot, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue;
      const dir = path.join(cratesRoot, entry.name);
      if (existsSync(path.join(dir, 'Cargo.toml')) && existsSync(path.join(dir, 'src'))) {
        list.push({ dir, relDir: path.join('crates', entry.name) });
      }
    }
  }
  return list;
}

function main() {
  rmSync(outDir, { recursive: true, force: true });
  mkdirSync(cratesOutDir, { recursive: true });

  const discovered = discoverWorkspaceCrates();
  const crateSummaries = [];
  const searchTuples = []; // [crateIndex, kindCode, name, module, summary]
  const KIND_CODE = { struct: 's', enum: 'e', trait: 't', fn: 'f', type: 'y', const: 'c', macro: 'm' };

  // Sort crates cleanly by architectural group order, then root `relega` first, then alphabetical
  const parsedCrates = [];

  for (const { dir, relDir } of discovered) {
    const cargoText = readFileSync(path.join(dir, 'Cargo.toml'), 'utf8');
    const meta = parseCargoToml(cargoText);
    if (!meta.name) continue;

    const srcDir = path.join(dir, 'src');
    const libPath = path.join(srcDir, 'lib.rs');
    const libSrc = existsSync(libPath) ? readFileSync(libPath, 'utf8') : '';
    const noStd = /#!\[(?:cfg_attr\([^\]]*,\s*)?no_std\)?\]/.test(libSrc);

    const rsFiles = walkRsFiles(srcDir, srcDir).sort((a, b) => a.relFromSrc.localeCompare(b.relFromSrc));
    const modules = [];
    const allItems = [];
    const rootReexports = [];
    const allImplMethods = new Map();
    let crateDoc = '';

    for (const f of rsFiles) {
      const modName = moduleNameFromRel(f.relFromSrc);
      const repoRel = relDir ? `${relDir}/src/${f.relFromSrc}` : `src/${f.relFromSrc}`;
      const res = parseRustFile(f.absPath, repoRel, modName);

      if (modName === 'root') {
        crateDoc = res.modDoc;
        rootReexports.push(...res.reexports);
      }

      for (const [typeName, methods] of res.implMethods.entries()) {
        const prev = allImplMethods.get(typeName) ?? [];
        allImplMethods.set(typeName, prev.concat(methods));
      }

      if (res.items.length > 0 || (modName !== 'root' && res.modDoc)) {
        modules.push({
          name: modName,
          file: repoRel,
          doc: modName === 'root' ? '' : firstSummaryLine(res.modDoc),
          count: res.items.length,
        });
      }

      allItems.push(...res.items);
    }

    // Attach inherent impl methods to matching structs/enums in this crate
    for (const item of allItems) {
      if (item.kind === 'struct' || item.kind === 'enum') {
        const ms = allImplMethods.get(item.name);
        if (ms && ms.length) {
          // Deduplicate by method name
          const seen = new Set();
          item.methods = ms.filter((m) => {
            if (seen.has(m.name)) return false;
            seen.add(m.name);
            return true;
          }).slice(0, 48);
        }
      }
    }

    // Fallback crateDoc to README.md intro if lib.rs had no `//!` comments
    if (!crateDoc && existsSync(path.join(dir, 'README.md'))) {
      const readme = readFileSync(path.join(dir, 'README.md'), 'utf8');
      crateDoc = readme.split('\n').slice(0, 32).join('\n').trim();
    }

    const counts = { struct: 0, enum: 0, trait: 0, fn: 0, type: 0, const: 0, macro: 0 };
    for (const it of allItems) {
      counts[it.kind] = (counts[it.kind] || 0) + 1;
    }

    const group = groupForCrate(meta.name);
    parsedCrates.push({
      name: meta.name,
      version: meta.version,
      description: meta.description || firstSummaryLine(crateDoc),
      groupId: group.id,
      layer: group.layer,
      noStd,
      relDir: relDir || '.',
      features: meta.features,
      workspaceDeps: meta.workspaceDeps,
      crateDoc,
      reexports: rootReexports.slice(0, 80),
      modules,
      counts,
      totalItems: allItems.length,
      items: allItems,
    });
  }

  const groupOrder = new Map(LAYER_GROUPS.map((g, idx) => [g.id, idx]));
  parsedCrates.sort((a, b) => {
    const ga = groupOrder.get(a.groupId) ?? 99;
    const gb = groupOrder.get(b.groupId) ?? 99;
    if (ga !== gb) return ga - gb;
    if (a.name === 'relega') return -1;
    if (b.name === 'relega') return 1;
    return a.name.localeCompare(b.name);
  });

  let totalItemsAll = 0;

  parsedCrates.forEach((crate, crateIdx) => {
    totalItemsAll += crate.totalItems;

    crateSummaries.push({
      name: crate.name,
      version: crate.version,
      description: crate.description,
      groupId: crate.groupId,
      layer: crate.layer,
      noStd: crate.noStd,
      relDir: crate.relDir,
      featuresCount: crate.features.length,
      counts: crate.counts,
      totalItems: crate.totalItems,
      moduleCount: crate.modules.length,
    });

    // Write full per-crate JSON
    writeFileSync(
      path.join(cratesOutDir, `${crate.name}.json`),
      JSON.stringify({
        name: crate.name,
        version: crate.version,
        description: crate.description,
        groupId: crate.groupId,
        layer: crate.layer,
        noStd: crate.noStd,
        relDir: crate.relDir,
        features: crate.features,
        workspaceDeps: crate.workspaceDeps,
        crateDoc: crate.crateDoc,
        reexports: crate.reexports,
        modules: crate.modules,
        counts: crate.counts,
        items: crate.items,
      }),
      'utf8'
    );

    // Compact global search tuple per item
    for (const item of crate.items) {
      searchTuples.push([
        crateIdx,
        KIND_CODE[item.kind] || 's',
        item.name,
        item.module === 'root' ? '' : item.module,
        item.summary.slice(0, 110),
      ]);
    }
  });

  const masterIndex = {
    generatedAt: new Date().toISOString(),
    totalCrates: crateSummaries.length,
    totalItems: totalItemsAll,
    groups: LAYER_GROUPS.map(({ id, layer, labelEn, labelRu }) => ({
      id,
      layer,
      labelEn,
      labelRu,
    })),
    crates: crateSummaries,
    search: searchTuples,
  };

  writeFileSync(path.join(outDir, 'index.json'), JSON.stringify(masterIndex), 'utf8');
  console.log(
    `Extracted API reference for ${crateSummaries.length} workspace crates (${totalItemsAll} public items) into website/public/api-data/`
  );
}

main();
