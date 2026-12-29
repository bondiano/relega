import { escapeHtml } from '../rich-text';
import type { Locale } from '../site';

const ALL_NODES = ['N-1', 'N-2', 'N-3', 'N-4', 'N-5', 'N-6', 'N-7', 'N-8'];
const NODE_COLORS = ['#c8441e', '#2d6a4f', '#2f6690', '#9c6644', '#6d597a', '#b56576', '#3a7ca5', '#588157'];
const KEY_COUNT = 1000;

function hash32(input: string): number {
  let h = 0x811c9dc5;
  for (let i = 0; i < input.length; i++) {
    h ^= input.charCodeAt(i);
    h = Math.imul(h, 0x01000193);
  }
  // Murmur3 fmix32 finalizer prevents clustering of sequential node labels like N-1#0..N-1#19.
  h ^= h >>> 16;
  h = Math.imul(h, 0x85ebca6b);
  h ^= h >>> 13;
  h = Math.imul(h, 0xc2b2ae35);
  h ^= h >>> 16;
  return h >>> 0;
}

interface RingPoint {
  at: number;
  node: string;
  nodeIdx: number;
}

function buildRing(nodes: string[], vnodes: number): RingPoint[] {
  const pts: RingPoint[] = [];
  for (let nIdx = 0; nIdx < nodes.length; nIdx++) {
    const node = nodes[nIdx];
    for (let v = 0; v < vnodes; v++) {
      pts.push({ at: hash32(`${node}#${v}`), node, nodeIdx: nIdx });
    }
  }
  pts.sort((a, b) => a.at - b.at);
  return pts;
}

function ringOwner(ring: RingPoint[], keyHash: number): string {
  let lo = 0;
  let hi = ring.length;
  while (lo < hi) {
    const mid = (lo + hi) >>> 1;
    if (ring[mid].at < keyHash) lo = mid + 1;
    else hi = mid;
  }
  return ring[lo < ring.length ? lo : 0].node;
}

function moduloOwner(nodes: string[], keyHash: number): string {
  return nodes[keyHash % nodes.length];
}

const KEY_HASHES = Array.from({ length: KEY_COUNT }, (_, i) => hash32(`actor-key-${i}`));

export function mountHashRingLab(container: HTMLElement, locale: Locale): void {
  const isRu = locale === 'ru';

  let nodeCount = 4;
  let vnodes = 24;
  let lastDelta: { from: number; to: number; ringMoved: number; modMoved: number } | null = null;

  function activeNodes(count = nodeCount): string[] {
    return ALL_NODES.slice(0, count);
  }

  function resize(nextCount: number) {
    const clamped = Math.max(2, Math.min(ALL_NODES.length, nextCount));
    if (clamped === nodeCount) return;
    const prevNodes = activeNodes(nodeCount);
    const nextNodes = activeNodes(clamped);
    const prevRing = buildRing(prevNodes, vnodes);
    const nextRing = buildRing(nextNodes, vnodes);
    let ringMoved = 0;
    let modMoved = 0;
    for (const h of KEY_HASHES) {
      if (ringOwner(prevRing, h) !== ringOwner(nextRing, h)) ringMoved += 1;
      if (moduloOwner(prevNodes, h) !== moduloOwner(nextNodes, h)) modMoved += 1;
    }
    lastDelta = { from: nodeCount, to: clamped, ringMoved, modMoved };
    nodeCount = clamped;
    render();
  }

  function render() {
    const nodes = activeNodes();
    const ring = buildRing(nodes, vnodes);
    const counts = new Map<string, number>();
    for (const n of nodes) counts.set(n, 0);
    for (const h of KEY_HASHES) {
      const owner = ringOwner(ring, h);
      counts.set(owner, (counts.get(owner) ?? 0) + 1);
    }

    const vals = [...counts.values()];
    const minShare = Math.min(...vals);
    const maxShare = Math.max(...vals);
    const ideal = Math.round(KEY_COUNT / nodes.length);

    // Draw up to 400 evenly sampled dots for crisp SVG performance
    const step = Math.max(1, Math.floor(ring.length / 400));
    const dotsSvg = ring
      .filter((_, i) => i % step === 0)
      .map((pt) => {
        const angle = (pt.at / 0x1_0000_0000) * Math.PI * 2 - Math.PI / 2;
        const x = (Math.cos(angle) * 86).toFixed(1);
        const y = (Math.sin(angle) * 86).toFixed(1);
        const color = NODE_COLORS[pt.nodeIdx % NODE_COLORS.length];
        return `<circle cx="${x}" cy="${y}" r="3.2" fill="${color}" />`;
      })
      .join('');

    const deltaHtml = lastDelta
      ? `<div class="lab-log-row lab-log-row--ok">
          ${
            isRu
              ? `Узлов: ${lastDelta.from} -> ${lastDelta.to} (из ${KEY_COUNT} ключей): Hash Ring перенёс <strong>${lastDelta.ringMoved} (${((lastDelta.ringMoved / KEY_COUNT) * 100).toFixed(1)}%)</strong>, а Modulo (hash % N) перенёс <strong>${lastDelta.modMoved} (${((lastDelta.modMoved / KEY_COUNT) * 100).toFixed(1)}%)</strong>.`
              : `Resize ${lastDelta.from} -> ${lastDelta.to} nodes (of ${KEY_COUNT} keys): Hash Ring moved <strong>${lastDelta.ringMoved} (${((lastDelta.ringMoved / KEY_COUNT) * 100).toFixed(1)}%)</strong> vs Modulo (hash % N) <strong>${lastDelta.modMoved} (${((lastDelta.modMoved / KEY_COUNT) * 100).toFixed(1)}%)</strong>.`
          }
        </div>`
      : `<div class="lab-log-row lab-log-row--info">
          ${
            isRu
              ? 'Нажмите «+ Добавить узел» или «- Убрать узел», чтобы сравнить долю переехавших ключей между Hash Ring и Modulo.'
              : 'Click "+ Add node" or "- Remove node" to compare key migration between Consistent Hash Ring and Modulo.'
          }
        </div>`;

    container.innerHTML = `
      <div class="lab-shell">
        <div class="lab-toolbar">
          <div class="lab-actions">
            <button type="button" class="btn-primary lab-btn" data-hr="add" ${nodeCount >= ALL_NODES.length ? 'disabled' : ''}>${isRu ? '+ Добавить узел' : '+ Add node'}</button>
            <button type="button" class="btn-secondary lab-btn" data-hr="remove" ${nodeCount <= 2 ? 'disabled' : ''}>${isRu ? '- Убрать узел' : '- Remove node'}</button>
          </div>
          <div class="lab-slider-inline">
            <label for="hr-vnodes">${isRu ? 'Виртуальных точек на узел:' : 'Virtual nodes / host:'} <strong>${vnodes}</strong></label>
            <input id="hr-vnodes" type="range" min="1" max="150" step="1" value="${vnodes}" data-slider="vnodes" />
          </div>
        </div>

        <div class="lab-grid-2">
          <div class="lab-panel lab-ring-wrap">
            <svg viewBox="-108 -108 216 216" class="lab-ring-svg" role="img" aria-label="Consistent hash ring">
              <circle cx="0" cy="0" r="86" fill="none" stroke="currentColor" stroke-opacity="0.22" stroke-width="1.5" />
              ${dotsSvg}
              <text x="0" y="-4" text-anchor="middle" class="lab-ring-num">${nodeCount}</text>
              <text x="0" y="14" text-anchor="middle" class="lab-ring-lbl">${isRu ? (nodeCount <= 4 ? 'узла' : 'узлов') : 'nodes'}</text>
            </svg>
          </div>

          <div class="lab-panel">
            <div class="lab-panel-head">
              <strong>${isRu ? `Распределение ${KEY_COUNT} ключей` : `Distribution of ${KEY_COUNT} keys`}</strong>
              <span>${isRu ? `идеал ~${ideal}, разброс ${minShare}..${maxShare}` : `ideal ~${ideal}, range ${minShare}..${maxShare}`}</span>
            </div>
            <div class="lab-shares">
              ${nodes
                .map((n, i) => {
                  const cnt = counts.get(n) ?? 0;
                  const pct = Math.min(100, Math.round((cnt / Math.max(1, maxShare)) * 100));
                  const color = NODE_COLORS[i % NODE_COLORS.length];
                  return `
                    <div class="lab-share-row">
                      <span class="lab-share-dot" style="background:${color}"></span>
                      <span class="lab-share-name">${escapeHtml(n)}</span>
                      <div class="lab-share-track"><div class="lab-share-fill" style="width:${pct}%;background:${color}"></div></div>
                      <strong class="lab-share-val">${cnt}</strong>
                    </div>
                  `;
                })
                .join('')}
            </div>
          </div>
        </div>

        ${deltaHtml}
      </div>
    `;
  }

  container.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest<HTMLElement>('button') : null;
    if (!btn) return;
    if (btn.dataset.hr === 'add') resize(nodeCount + 1);
    else if (btn.dataset.hr === 'remove') resize(nodeCount - 1);
  });

  container.addEventListener('input', (ev) => {
    const inp = ev.target instanceof HTMLInputElement ? ev.target : null;
    if (inp?.dataset.slider === 'vnodes') {
      vnodes = Number(inp.value);
      lastDelta = null;
      render();
    }
  });

  render();
}
