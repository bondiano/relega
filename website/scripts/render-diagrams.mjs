/**
 * Relega Braun / Ulm Drafting-Plate Diagram Generator
 *
 * Compiles every `.d2` architecture/sequence diagram in `docs/diagrams/d2/`
 * and every `.dot` TLA+ formal graph in `docs/diagrams/tla/` into unified,
 * publication-grade SVG drafting plates matching the Relega design system:
 *   - Warm drafted limestone sheet (#eae7dc) + crisp two-level orthographic grid (24px / 96px)
 *   - Architectural prefix palette (cobalt channels, cardstock engine, teal queues,
 *     brass storage cylinders, charcoal telemetry, signal-vermilion actors)
 *   - Precision hairline borders, crisp arrowheads, warm non-white label washes,
 *     and engraved monospace `FIG.` plate index stamps.
 */

import { execFileSync } from 'node:child_process';
import { mkdtempSync, readdirSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const repoRoot = path.resolve(__dirname, '..', '..');
const d2Dir = path.join(repoRoot, 'docs/diagrams/d2');
const tlaDir = path.join(repoRoot, 'docs/diagrams/tla');

const D2_THEME_HEADER = `vars: {
  d2-config: {
    theme-overrides: {
      N1: "#181a20"
      N2: "#4b4a43"
      N3: "#75736a"
      N4: "#b6b19e"
      N5: "#cfcab7"
      N6: "#f3f0e6"
      N7: "#eae7dc"
      B1: "#252934"
      B2: "#1d4e89"
      B3: "#f7f5ee"
      B4: "#eae7dc"
      B5: "#e2dfd2"
      B6: "#f7f5ee"
      AA2: "#146b5c"
      AA4: "#dff0eb"
      AA5: "#eef6f3"
      AB4: "#f4ecd6"
      AB5: "#f9f4e6"
    }
  }
}
`;

function styleRuleForId(id, isSeq) {
  if (id.startsWith('ex_')) {
    return `${id}.style: { fill: "#e2eaf4"; stroke: "#1d4e89"; stroke-width: 2; border-radius: 6; font-color: "#122640"; bold: true; shadow: true }`;
  }
  if (id.startsWith('db_')) {
    return `${id}.shape: cylinder\n${id}.style: { fill: "#f4ecd6"; stroke: "#9a6d14"; stroke-width: 2; font-color: "#3d2904"; bold: true; shadow: true }`;
  }
  if (id.startsWith('qu_')) {
    return `${isSeq ? '' : `${id}.shape: queue\n`}${id}.style: { fill: "#dff0eb"; stroke: "#146b5c"; stroke-width: 2; border-radius: 6; font-color: "#0e3830"; bold: true; shadow: true }`;
  }
  if (id.startsWith('ops_')) {
    return `${id}.style: { fill: "#232630"; stroke: "#111318"; stroke-width: 2; border-radius: 6; font-color: "#efece0"; bold: true; shadow: true }`;
  }
  if (id.startsWith('mf_')) {
    return `${id}.style: { fill: "#f6e5de"; stroke: "#cf4520"; stroke-width: 2; border-radius: 6; font-color: "#4a1709"; bold: true; shadow: true }`;
  }
  if (id.endsWith('_user')) {
    return `${id}.style: { fill: "#f6e5de"; stroke: "#cf4520"; stroke-width: 2; border-radius: 16; font-color: "#4a1709"; bold: true; shadow: true }`;
  }
  if (id.startsWith('cpp_') || id.startsWith('dag_') || id.startsWith('j_') || id.startsWith('py_')) {
    return `${id}.style: { fill: "#f8f6ef"; stroke: "#242833"; stroke-width: 2; border-radius: 6; font-color: "#181a20"; bold: true; shadow: true }`;
  }
  return null;
}

function buildStyledD2Source(rawSource) {
  const isSeq = /shape:\s*sequence[_-]diagram/.test(rawSource);
  const declaredIds = new Set();
  const lines = rawSource.split('\n');
  for (const line of lines) {
    const m = line.match(/^\s*([a-zA-Z0-9_]+)\s*:/);
    if (m) {
      const id = m[1];
      if (!['direction', 'shape', 'label', 'vars', 'style', 'classes'].includes(id)) {
        declaredIds.add(id);
      }
    }
  }

  const styleFooter = [
    '',
    '# Relega Braun/Ulm drafting styles (injected at render time)',
    '(** -> **)[*].style: { stroke: "#2a3040"; stroke-width: 2; font-color: "#181a20"; font-size: 15 }',
    '(** <-> **)[*].style: { stroke: "#1d4e89"; stroke-width: 2; font-color: "#181a20"; font-size: 15 }',
  ];

  for (const id of declaredIds) {
    const rule = styleRuleForId(id, isSeq);
    if (rule) styleFooter.push(rule);
  }

  return `${D2_THEME_HEADER}\n${rawSource}\n${styleFooter.join('\n')}\n`;
}

function buildDraftingPlateBackdrop(vbX, vbY, vbW, vbH, figCode) {
  const gridId = `relega-grid-${figCode.replace(/[^a-zA-Z0-9]/g, '')}`;
  const gridMajorId = `${gridId}-major`;
  const stampX = (vbX + vbW - 18).toFixed(1);
  const stampY = (vbY + 22).toFixed(1);
  const rx = (vbX + 8).toFixed(1);
  const ry = (vbY + 8).toFixed(1);
  const rw = Math.max(20, vbW - 16).toFixed(1);
  const rh = Math.max(20, vbH - 16).toFixed(1);

  return `<defs>
    <pattern id="${gridId}" width="24" height="24" patternUnits="userSpaceOnUse">
      <path d="M 24 0 L 0 0 0 24" fill="none" stroke="#d9d5c5" stroke-width="0.75"/>
    </pattern>
    <pattern id="${gridMajorId}" width="96" height="96" patternUnits="userSpaceOnUse">
      <rect width="96" height="96" fill="url(#${gridId})"/>
      <path d="M 96 0 L 0 0 0 96" fill="none" stroke="#c8c3b0" stroke-width="1"/>
    </pattern>
  </defs>
  <rect x="${vbX}" y="${vbY}" width="${vbW}" height="${vbH}" fill="#eae7dc"/>
  <rect x="${vbX}" y="${vbY}" width="${vbW}" height="${vbH}" fill="url(#${gridMajorId})"/>
  <rect x="${rx}" y="${ry}" width="${rw}" height="${rh}" fill="none" stroke="#c4bfaa" stroke-width="1" rx="4"/>
  <text x="${stampX}" y="${stampY}" text-anchor="end" font-family="'JetBrains Mono', ui-monospace, SFMono-Regular, Menlo, monospace" font-size="11" font-weight="700" letter-spacing="0.8" fill="#6f6c61">${figCode}</text>`;
}

function postProcessD2Svg(svg, figCode) {
  // Replace D2's harsh white canvas rect with our orthographic limestone drafting sheet
  let out = svg;

  // Extract inner SVG viewBox so the grid & stamp align cleanly
  const innerVb = out.match(/<svg class="d2-[^"]+d2-svg"[^>]*viewBox="([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)"/);
  if (innerVb) {
    const [, x, y, w, h] = innerVb.map(Number);
    const backdrop = buildDraftingPlateBackdrop(x, y, w, h, figCode);
    out = out.replace(
      /<rect[^>]*class="[^"]*fill-N7[^"]*"[^>]*\/>/,
      backdrop
    );
  }

  // Soften remaining pure white label washes / fills into warm limestone
  out = out.replace(/fill="#FFFFFF"/gi, 'fill="#eae7dc"');
  out = out.replace(/fill="#ffffff"/g, 'fill="#eae7dc"');
  out = out.replace(/class="edge-label-wash fill-N7"/g, 'class="edge-label-wash fill-N7" stroke="#d5d0be" stroke-width="0.75"');

  // Calibrate drop-shadow filter so cards look machined rather than blurry
  out = out.replace(
    /<feDropShadow[^>]*\/>/g,
    '<feDropShadow dx="0" dy="2" stdDeviation="2.2" flood-color="#181a20" flood-opacity="0.14"/>'
  );

  // Ensure crisp readable typography & clean dark ink on message labels
  out = out.replace(/fill="#676C7E"/gi, 'fill="#30333d"');
  out = out.replace(/stroke="#0D32B2"/gi, 'stroke="#252934"');
  out = out.replace(/fill="#0D32B2"/gi, 'fill="#1d4e89"');
  out = out.replace(/stroke-dasharray="5,5"/g, 'stroke-dasharray="4 4" stroke="#9d998a"');

  return out;
}

function themeDotSource(rawDot) {
  let themed = rawDot;

  // Replace root graph styling with Braun/Ulm drafting tokens
  themed = themed.replace(/bgcolor="white"/g, 'bgcolor="transparent"');
  themed = themed.replace(/fontname="Helvetica"/g, 'fontname="Carlito, Helvetica Neue, Arial, sans-serif"');

  // Remap generic Tailwind-y DOT colors into our exact industrial archival pigments
  const colorMap = [
    ['#f1f5f9', '#f7f5ee'],
    ['#f8fafc', '#f5f2e8'],
    ['#dbeafe', '#e2eaf4'],
    ['#bfdbfe', '#d5e2f2'],
    ['#e0e7ff', '#e7e4f3'],
    ['#fef3c7', '#f4ecd6'],
    ['#dcfce7', '#dff0eb'],
    ['#d1fae5', '#d2ebe4'],
    ['#fee2e2', '#f6e5de'],
    ['#fecaca', '#f2d8ce'],
    ['#1d4ed8', '#1d4e89'],
    ['#1e3a8a', '#153a66'],
    ['#4338ca', '#242833'],
    ['#b45309', '#9a6d14'],
    ['#15803d', '#146b5c'],
    ['#047857', '#0f564a'],
    ['#059669', '#146b5c'],
    ['#065f46', '#0f473d'],
    ['#dc2626', '#cf4520'],
    ['#991b1b', '#a83416'],
    ['#475569', '#3f434e'],
    ['#64748b', '#5d5b53'],
    ['#94a3b8', '#7d7a6f'],
    ['#1e293b', '#181a20'],
  ];

  for (const [from, to] of colorMap) {
    themed = themed.replaceAll(from, to);
  }

  return themed;
}

function postProcessDotSvg(svg, figCode) {
  let out = svg;
  const vb = out.match(/viewBox="([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)\s+([-\d.]+)"/);
  if (vb) {
    const [, x, y, w, h] = vb.map(Number);
    const backdrop = buildDraftingPlateBackdrop(x, y, w, h, figCode);
    // Insert drafting plate right after <svg ...>
    out = out.replace(/(<svg[^>]*>)/, `$1\n${backdrop}`);
  }
  // Remove Graphviz white polygon backdrop if any
  out = out.replace(/<polygon fill="white" stroke="none"[^>]*\/>/i, '');
  out = out.replace(/<polygon fill="#ffffff" stroke="none"[^>]*\/>/i, '');
  return out;
}

function main() {
  const workDir = mkdtempSync(path.join(tmpdir(), 'relega-diagrams-'));
  let d2Count = 0;
  let tlaCount = 0;

  try {
    // 1. Render all D2 diagrams in docs/diagrams/d2/
    const d2Files = readdirSync(d2Dir)
      .filter((f) => f.endsWith('.d2'))
      .sort();

    for (const file of d2Files) {
      const base = file.replace(/\.d2$/, '');
      const numMatch = base.match(/^(\d+)/);
      const figCode = `FIG. D2-${numMatch ? numMatch[1] : base.toUpperCase()}`;
      const srcPath = path.join(d2Dir, file);
      const outSvgPath = path.join(d2Dir, `${base}.svg`);
      const tmpIn = path.join(workDir, file);
      const tmpOut = path.join(workDir, `${base}.svg`);

      const raw = readFileSync(srcPath, 'utf8');
      const styled = buildStyledD2Source(raw);
      writeFileSync(tmpIn, styled, 'utf8');

      execFileSync('d2', ['--layout', 'dagre', '--pad', '42', '--theme', '0', tmpIn, tmpOut], {
        stdio: 'pipe',
      });

      const rawSvg = readFileSync(tmpOut, 'utf8');
      const finishedSvg = postProcessD2Svg(rawSvg, figCode);
      writeFileSync(outSvgPath, finishedSvg, 'utf8');
      d2Count += 1;
    }

    // 2. Render all TLA+ DOT formal graphs in docs/diagrams/tla/
    const dotFiles = readdirSync(tlaDir)
      .filter((f) => f.endsWith('.dot'))
      .sort();

    for (let i = 0; i < dotFiles.length; i++) {
      const file = dotFiles[i];
      const base = file.replace(/\.dot$/, '');
      const figCode = `FIG. TLA-0${i + 1}`;
      const srcPath = path.join(tlaDir, file);
      const outSvgPath = path.join(tlaDir, `${base}.svg`);
      const tmpIn = path.join(workDir, file);

      const raw = readFileSync(srcPath, 'utf8');
      writeFileSync(tmpIn, themeDotSource(raw), 'utf8');

      const rawSvg = execFileSync('dot', ['-Tsvg', tmpIn], { encoding: 'utf8' });
      const finishedSvg = postProcessDotSvg(rawSvg, figCode);
      writeFileSync(outSvgPath, finishedSvg, 'utf8');
      tlaCount += 1;
    }

    console.log(`Rendered ${d2Count} D2 drafting-plate SVGs and ${tlaCount} TLA+ formal graph SVGs.`);
  } finally {
    rmSync(workDir, { recursive: true, force: true });
  }
}

main();
