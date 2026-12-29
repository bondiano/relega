import { ATLAS_DATA, ATLAS_DOC_ROUTES, type AtlasFlow, type AtlasLayer, type AtlasMode } from './atlas-data';
import { atlasIcon } from './atlas-icons';
import { GITHUB_REPO, withBase, type Locale } from './site';

export function mountAtlas(locale: Locale) {
  const bundle = ATLAS_DATA[locale];
  const { layers, modes, flows, checks, exchanges, nav, ui } = bundle;
  const docPrefix = locale === 'ru' ? withBase('/ru/docs/') : withBase('/docs/');

  const $ = <T extends Element = HTMLElement>(selector: string): T | null =>
    document.querySelector<T>(selector);
  const byId = <T extends { id: string }>(list: T[], id?: string): T | undefined =>
    list.find((item) => item.id === id);

  const page = $('#page');
  const searchDialog = $<HTMLDialogElement>('#search');
  const navEl = $('#navigation');
  const queryEl = $<HTMLInputElement>('#query');
  const hitsEl = $('#hits');
  const toastEl = $('#toast');
  if (!page || !searchDialog || !navEl || !queryEl || !hitsEl || !toastEl) return;

  const compact = matchMedia('(max-width: 700px)');

  interface State {
    flow: AtlasFlow | null;
    mode: AtlasMode | null;
    layer: AtlasLayer | null;
    topic: number;
    step: number;
    section: string;
  }

  let state: State = { flow: null, mode: null, layer: null, topic: 0, step: 0, section: 'map' };
  let view: 'stack' | 'links' = 'stack';
  let storyView: 'stack' | 'links' = 'links';
  let scale = 1;
  let dx = 0;
  let dy = 0;
  let expanded = false;
  let autoplay = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let toastTimer: ReturnType<typeof setTimeout> | undefined;
  let searchItems: Array<{ title: string; type: string; url: string; rank: number }> = [];
  let searchIndex = 0;

  const icon = atlasIcon;

  const action = (name: string, label: string, glyph: string, extra = '') =>
    `<button type="button" class="icon-button" data-action="${name}" title="${label}" aria-label="${label}" ${extra}>${icon(glyph)}</button>`;
  const back = (href = '#map', text = ui.backMap) =>
    `<a class="back" href="${href}">${icon('back', 17)}${text}</a>`;
  const primary = (href: string, label: string) =>
    `<a class="primary" href="${href}">${icon('play', 18)}${label}</a>`;
  const row = (href: string, glyph: string, title: string, extra = '') =>
    `<a class="link-row" href="${href}"><span class="row-glyph">${icon(glyph, 21)}</span><span>${title}</span>${extra}${icon('right', 17)}</a>`;

  const source = (path: string) => {
    const docSlug = ATLAS_DOC_ROUTES[path];
    if (docSlug) {
      return `<a class="source" href="${docPrefix}${docSlug}">${icon('file', 17)}<span>${path}</span>${icon('right', 15)}</a>`;
    }
    const href = `${GITHUB_REPO}/blob/main/${path}`;
    return `<a class="source" href="${href}" target="_blank" rel="noopener noreferrer">${icon(/\.md$/.test(path) ? 'file' : 'code', 17)}<span>${path}</span>${icon('open', 16)}</a>`;
  };

  const flowRow = (id: string) => {
    const f = byId(flows, id);
    return f ? row('#flows/' + id, 'route', f.title) : '';
  };
  const proofLink = (id: string) => {
    const c = byId(checks, id);
    return c ? row('#checks/' + id, 'checks', c.title) : '';
  };
  const layerLink = (id: string) => {
    const l = byId(layers, id);
    return l ? `<a class="layer-link ${id}" href="#layer/${id}">${icon(l.icon, 17)}${l.title}</a>` : '';
  };

  // Isometric PCB 5-layer diagram generator (reused from Atlas visual craft)
  const projection = 'matrix(1 .435 -1 .435 0 0)';
  const repeat = (count: number, draw: (i: number) => string) =>
    Array.from({ length: count }, (_, i) => draw(i)).join('');
  const palette = [
    ['#e3f3ff', '#98cfff', '#5eacff', '#277aec', '#1452ce'],
    ['#f1eaff', '#cfbbff', '#ad8afa', '#8959ea', '#6231c3'],
    ['#dcfff6', '#86ead7', '#4cd2b9', '#13aa94', '#00766f'],
    ['#fff5dc', '#ffdc90', '#ffbd5b', '#f99027', '#cf5704'],
    ['#ffedf0', '#ffb9c9', '#ff90a4', '#f15b7d', '#c02c58'],
  ];

  function gradient(id: string, colors: string[], direction = '') {
    return `<linearGradient id="${id}" ${direction}>${colors
      .map((color, i) => `<stop offset="${i / (colors.length - 1)}" stop-color="${color}"/>`)
      .join('')}</linearGradient>`;
  }

  function defs() {
    return `<defs>
      <filter id="plate-shadow" x="-35%" y="-50%" width="170%" height="220%"><feGaussianBlur stdDeviation="13"/></filter>
      <filter id="part-shadow" x="-40%" y="-60%" width="180%" height="240%"><feGaussianBlur stdDeviation="4"/></filter>
      ${palette
        .map(
          ([ice, light, base, deep, dark], i) =>
            gradient('surface' + i, [ice, light, base, light], 'x1="0" y1="0" x2=".77" y2="1"') +
            gradient('rim' + i, [light, deep, base, light, base, dark, deep, base, light]) +
            gradient('side' + i, [deep, base, deep, dark, deep]) +
            gradient('tile' + i, ['#ffffff', ice, light], 'x2=".6" y2="1"')
        )
        .join('')}
      <pattern id="grid" width="18" height="18" patternUnits="userSpaceOnUse">
        <path d="M0 18V0H18" stroke="white" opacity=".27" stroke-width="1" fill="none"/>
      </pattern>
    </defs>`;
  }

  const square = (w: number, r: number, attrs: string) =>
    `<rect x="${-w / 2}" y="${-w / 2}" width="${w}" height="${w}" rx="${r}" ${attrs}/>`;

  function board(i: number) {
    const [, light, base, deep, dark] = palette[i];
    const path = 'M-213-7Q-229 0-213 7L-17 92Q0 99 17 92L213 7Q229 0 213-7L17-92Q0-99-17-92Z';
    const edge = 'M-221 0Q-221 3.5-213 7L-17 92Q0 99 17 92L213 7Q221 3.5 221 0';
    return `<path d="${path}" transform="translate(0 42) scale(.99 1)" filter="url(#plate-shadow)" fill="${dark}" opacity="${i === 4 ? 0.19 : 0.25}"/>
      <path d="${edge}v19q0 3.5-8 7L17 111q-17 7-34 0L-213 26q-8-3.5-8-7Z" fill="url(#rim${i})" stroke="${deep}" stroke-width="1"/>
      <path d="${edge}" transform="translate(0 16)" stroke="${dark}" fill="none" stroke-width="1.5" opacity=".42"/>
      <path d="${edge}" transform="translate(0 13)" stroke="white" fill="none" stroke-width="1" opacity=".75"/>
      <path d="${path}" fill="url(#surface${i})" stroke="${deep}" stroke-width="1.15"/>
      <path d="${path}" transform="scale(.994 .986)" fill="none" stroke="white" stroke-width="2.2" opacity=".9"/>
      <g transform="${projection}">
        ${square(210, 11, 'fill="url(#grid)" stroke="white" stroke-width="1.2" opacity=".75"')}
        ${square(202, 9, `fill="none" stroke="${deep}" stroke-dasharray="2 4" opacity=".48"`)}
        ${repeat(
          4,
          (n) => `<g transform="rotate(${90 * n})">
          <circle cx="92" cy="92" r="5" fill="${deep}" stroke="white" stroke-width="1.6"/>
          <circle cx="92" cy="92" r="2" fill="${light}"/>
          ${repeat(3, (j) => `<path d="M${-40 + 9 * j} -99v7" stroke="${deep}" stroke-width="3" opacity=".6"/>`)}
          <g fill="none" stroke="#fff" stroke-width="1.6" opacity=".9">
            <path d="M-94-80v19l15 15v20l17 17h12M-84-83v14l14 14v21l19 18M-79-19l-15-15v-13"/>
            <circle cx="-94" cy="-80" r="3" fill="${base}"/><circle cx="-84" cy="-83" r="3" fill="${base}"/>
            <circle cx="-79" cy="-19" r="2.4" fill="${base}"/>
          </g>
          <path d="M-90-65v7l14 14v15l12 12M-66-82v22l8 8" stroke="${deep}" fill="none" opacity=".45"/>
        </g>`
        )}
      </g>
      <g transform="matrix(1 .435 0 1 -184 26)" fill="${dark}">
        ${repeat(5, (n) => `<rect x="${n * 7}" y="1" width="3" height="6" rx="1.3" opacity=".8"/>`)}
        <rect x="110" y="0" width="25" height="7" rx="2" opacity=".7"/>
        <path d="M114 3h16" stroke="${light}" stroke-width="2"/>
      </g>
      <g transform="matrix(1 -.435 0 1 152 39)">
        ${repeat(3, (n) => `<circle cx="${n * 10}" cy="3" r="3" fill="#fff" stroke="${deep}"/>`)}
      </g>`;
  }

  function tile(i: number, x: number, y: number, w: number, h: number, content = '', dark = false) {
    const r = Math.min(7, w / 5);
    const face = (tone: string, stroke: string) =>
      square(w, r, `fill="${tone}" stroke="${stroke}" stroke-width="1.6"`);
    return `<g transform="translate(${x} ${y - h})">
      <g transform="translate(0 ${h + 4}) ${projection}" filter="url(#part-shadow)" opacity=".37">${face(palette[i][4], 'none')}</g>
      <g transform="translate(0 ${h}) ${projection}">${face(palette[i][4], palette[i][4])}</g>
      <path d="M${3 - w} 0H${w - 3}v${h}l${3 - w} ${w * 0.435 - 1}l${3 - w} ${1 - w * 0.435}Z" fill="url(#side${i})"/>
      <g transform="${projection}">${face(`url(#${dark ? 'side' : 'tile'}${i})`, '#fff')}${content}</g>
    </g>`;
  }

  function channelsPart() {
    const symbols = [
      '<path d="m-20-15 24-7 17 15v22l-26 7-16-14zm0 0L-4 0l25-7M-4 0v22" fill="none" stroke="currentColor" stroke-width="4"/>',
      '<path d="M-23-1 22-20 12 20-2 9l-7 6 1-10L14-13-12 3Z" fill="currentColor"/>',
      '<g fill="none" stroke="currentColor" stroke-width="3.3"><circle r="19"/><ellipse rx="9" ry="19"/><path d="M-19 0h38M-15-11h30M-15 11h30"/></g>',
      '<path d="M-13 12c-1-2-2-2-1-3 10 5 18 5 28 0 1 1 0 1-1 3l-5 2 3 5q8-1 13-7-1-17-9-26l-9-3-2 4h-8l-2-4-10 3q-7 9-8 26l13 7 3-5Z" fill="currentColor"/><g fill="white"><ellipse cx="-8" cy="2" rx="4" ry="5"/><ellipse cx="8" cy="2" rx="4" ry="5"/></g>',
    ];
    return [
      [0, -37],
      [-88, 1],
      [88, 1],
      [0, 39],
    ]
      .map(([x, y], j) => tile(0, x, y, 71, 12, `<g color="#216fe0">${symbols[j]}</g>`))
      .join('');
  }

  function queuesPart() {
    return (
      `<g transform="${projection}">
      ${repeat(3, (n) => `<rect x="-58" y="${-47 + 42 * n}" width="132" height="28" rx="13" fill="#8353d7" opacity=".52" stroke="white" stroke-width="2"/>`)}
    </g>` +
      repeat(3, (n) =>
        repeat(4, (k) => {
          const a = k * 31 - 40;
          const b = 42 * n - 33;
          return tile(
            1,
            a - b,
            (a + b) * 0.435,
            22,
            10,
            k === 3 ? '<path d="m-3-5 7 5-7 5Z" fill="white"/>' : '',
            k === 3
          );
        })
      )
    );
  }

  function chipPart() {
    return (
      `<g transform="translate(0 18) ${projection}">
      ${repeat(
        4,
        (k) =>
          `<g transform="rotate(${90 * k})">${repeat(
            7,
            (n) =>
              `<path d="M${-28 + 9 * n} -36v-14" stroke="#087e79" stroke-width="5"/><path d="M${-28 + 9 * n} -38v-14" stroke="#f0fffc" stroke-width="3"/>`
          )}</g>`
      )}
      </g>` +
      tile(2, 0, 20, 78, 13, '', true) +
      tile(
        2,
        0,
        6,
        56,
        8,
        '<path fill="#00897b" d="M-19-9 0-18 19-9 0 0ZM-19-3 0 6 19-3v6L0 12-19 3ZM-19 8 0 17 19 8v5L0 22-19 13Z"/>'
      )
    );
  }

  function storagePart() {
    return [-80, 80, 0]
      .map(
        (x, n) => `<g transform="translate(${x} ${n === 2 ? 52 : 14})">
      <ellipse cx="0" cy="4" rx="36" ry="16" fill="#bb5e00" opacity=".34" filter="url(#part-shadow)"/>
      ${repeat(
        3,
        (j) => `<g transform="translate(0 ${-13 * j})">
        <path d="M-34-12v11a34 14 0 0 0 68 0v-11" fill="url(#rim3)" stroke="#fff" stroke-width="1.3"/>
        <ellipse cy="-12" rx="34" ry="14" fill="url(#tile3)" stroke="#fff" stroke-width="1.4"/>
        <circle cx="15" cy="6" r="1.85" fill="white"/>
      </g>`
      )}
    </g>`
      )
      .join('');
  }

  function clusterPart() {
    return (
      `<path d="M-92-2H92L0 50Z" fill="none" stroke="#c92a5d" stroke-width="6"/><path d="M-92-2H92L0 50Z" fill="none" stroke="white" stroke-width="2.5"/>` +
      [-92, 92, 0]
        .map((x) =>
          repeat(
            2,
            (j) =>
              tile(
                4,
                x,
                (x ? 1 : 51) - 18 * j,
                44,
                15,
                square(28, 4, 'fill="none" stroke="#ed5484" stroke-width="1.8"')
              ) +
              `<path d="M${x - 31} ${(x ? 1 : 51) - 18 * j - 5 + 13}l9 4" stroke="white" stroke-width="3" stroke-linecap="round"/>`
          )
        )
        .join('')
    );
  }

  function plateLabel(layer: AtlasLayer, i: number, isCompact: boolean) {
    const sign = i % 2 ? -1 : 1;
    const start = isCompact ? 148 : 181;
    const end = isCompact ? 247 : 282;
    const lift = isCompact ? 0 : -20;
    const dyLbl = isCompact ? 15 : -4;
    const x = (end + 13) * sign;
    return `<g class="label" transform="translate(0 ${dyLbl})" text-anchor="${sign === 1 ? 'start' : 'end'}">
      <path d="M${sign * start} 0h${sign * 35}l${sign * 28} ${lift}H${sign * end}" stroke="currentColor" fill="none" stroke-width="1.7"/>
      <circle cx="${sign * start}" r="6.8" fill="currentColor" stroke="white" stroke-width="2.5"/>
      <rect x="${sign === 1 ? end : -475}" y="-53" width="${475 - end}" height="79" fill="transparent"/>
      <text x="${x}" y="${lift + 1}" class="label-title">${layer.title}</text>
      <text x="${x}" y="${lift + 29}" class="label-code">${layer.sub}</text>
    </g>`;
  }

  function stackDiagram(isCompact: boolean) {
    const parts = [channelsPart, queuesPart, chipPart, storagePart, clusterPart];
    const pitch = isCompact ? 175 : 138;
    const center = 480;
    const height = 4 * pitch + 276;
    const output = layers.map(
      (layer, i) => `<g transform="translate(${center} ${122 + i * pitch})">
      <g data-layer="${layer.id}" class="plate ${layer.id}" role="link" tabindex="0" aria-label="${layer.title}">
        <g class="assembly">${board(i)}${parts[i]()}</g>
        ${plateLabel(layer, i, isCompact)}
      </g>
    </g>`
    );
    return `<svg class="stack${isCompact ? ' compact' : ''}" viewBox="0 0 960 ${height}" aria-label="${ui.diagram.stackAria}">
      ${defs()}
      ${[283, 480, 677].map((x) => `<path d="M${x} 94v${4 * pitch + 94}" class="guide"/>`).join('')}
      ${output.reverse().join('')}
    </svg>`;
  }

  function routesDiagram() {
    const node = (layer: AtlasLayer, x: number, y: number, title: string, desc: string) =>
      `<g transform="translate(${x} ${y})" class="plate ${layer.id}" data-layer="${layer.id}" role="link" tabindex="0" aria-label="${title}">
      <rect x="-112" y="-62" width="224" height="124" rx="18" stroke="currentColor" stroke-width="2" class="node-bg"/>
      <g transform="translate(-13 -44)">${icon(layer.icon, 26)}</g>
      <text class="label-title" y="12">${title}</text><text class="label-code" y="39">${desc}</text></g>`;
    if (state.mode?.id === 'device') {
      const [t0, d0, t1, d1, t2, d2] = ui.diagram.deviceNodes;
      return `<svg class="graph" viewBox="0 0 800 630" aria-label="${ui.diagram.deviceAria}" text-anchor="middle">
        <g class="branches" fill="none" stroke-width="2.5">
          <path d="M400 156v89m-10-10 10 10 10-10M400 389v79m-10-10 10 10 10-10"/>
        </g>
        ${node(layers[0], 400, 88, t0, d0)}
        ${node(layers[2], 400, 318, t1, d1)}
        ${node(layers[2], 400, 543, t2, d2)}
      </svg>`;
    }
    const [n0, s0, n1, s1, n2, s2, n3, s3, n4, s4] = ui.diagram.routeNodes;
    return `<svg class="graph" viewBox="0 0 800 630" aria-label="${ui.diagram.routesAria}" text-anchor="middle">
      <defs><marker id="arrow" markerWidth="7" markerHeight="7" refX="5" refY="3" orient="auto-start-reverse"><path d="M0 0L6 3 0 6Z" fill="context-stroke"/></marker></defs>
      <g class="branches" fill="none" stroke-width="2.5" marker-end="url(#arrow)">
        <path d="M400 155v99"/><path d="M400 194H162q-20 0-20 20v40"/><path d="M400 194h238q20 0 20 20v40"/>
        <path d="M400 382v92" marker-start="url(#arrow)"/><path d="M142 382v54q0 20 20 20h150v18" marker-start="url(#arrow)"/><path d="M658 382v54q0 20-20 20H488v18" marker-start="url(#arrow)"/>
      </g>
      ${node(layers[0], 400, 88, n0, s0)}
      ${node(layers[1], 142, 318, n1, s1)}
      ${node(layers[3], 400, 318, n2, s2)}
      ${node(layers[4], 658, 318, n3, s3)}
      ${node(layers[2], 400, 543, n4, s4)}
    </svg>`;
  }

  function sequenceDiagram(flow: AtlasFlow, narrow: boolean) {
    const { actors, arrows } = exchanges[flow.id];
    if (narrow) {
      return `<ol class="exchange-list">${arrows
        .map(
          ([from, to, message], i) =>
            `<li><button type="button" data-step="${i}" class="exchange ${flow.steps[i][0]}">
          <b>${i + 1}</b><span>${actors[from]} → ${actors[to]}<strong>${message}</strong></span>
        </button></li>`
        )
        .join('')}</ol>`;
    }
    const gap = 640 / (actors.length - 1);
    const x = (n: number) => 120 + n * gap;
    const height = 145 + arrows.length * 88;
    return `<svg class="sequence" viewBox="0 0 860 ${height}" text-anchor="middle" aria-label="${ui.diagram.sequenceAria}">
      ${actors
        .map(
          (name, i) => `<path d="M${x(i)} 80V${height - 25}" class="guide"/>
        <rect x="${x(i) - 90}" y="10" width="180" height="62" rx="14" class="participant"/>
        <text x="${x(i)}" y="49" class="label-title">${name}</text>`
        )
        .join('')}
      ${arrows
        .map(([a, b, label], i) => {
          const sign = Math.sign(b - a);
          const end = x(b) - sign * 5;
          const center = (x(a) + x(b)) / 2;
          return `<g class="exchange ${flow.steps[i][0]}" data-step="${i}" transform="translate(0 ${155 + i * 88})" role="button" aria-label="${ui.diagram.stepAria(i + 1, label)}" tabindex="0">
          <rect class="lane" x="6" y="-57" width="848" height="80" rx="16"/>
          <circle class="number" cx="47" cy="-17" r="18"/><text x="47" y="-10" class="index">${i + 1}</text>
          <path class="connector" d="M${x(a)} 0H${end}" stroke="currentColor" stroke-width="2.5"/>
          <circle cx="${x(a)}" r="6" fill="currentColor"/>
          <path d="M${end} 0l${-15 * sign} -8v16Z" fill="currentColor"/>
          <text class="message" x="${center}" y="-18">${label}</text>
        </g>`;
        })
        .join('')}
    </svg>`;
  }

  function home() {
    return `<div class="intro">
      <h1>${ui.homeTitleLine1} <br>${ui.homeTitleLine2}</h1>
      <p class="lead">${ui.homeLead}</p>
      ${primary('#flows/telegram', ui.homeCta)}
    </div>
    <div class="mode-list">
      <h2>${ui.modesHeading}</h2>
      ${modes.map((m) => row('#mode/' + m.id, m.icon, m.title)).join('')}
    </div>`;
  }

  function layerNotes(layer: AtlasLayer) {
    return `<div class="notes ${layer.id}">
      ${back()}
      <h1>${layer.title}</h1>
      <p class="lead">${layer.summary}</p>
      <div class="topics">
        ${layer.points
          .map(
            ([title, text, path], index) => `<details ${index === state.topic ? 'open' : ''}>
          <summary>${title}${icon('plus', 18)}</summary>
          <p>${text}</p>${source(path)}
        </details>`
          )
          .join('')}
      </div>
      <h2>${ui.scenariosHeading}</h2>${layer.flows.map(flowRow).join('')}
      <h2>${ui.checkHeading}</h2>${proofLink(layer.proof)}
      <h2>${ui.filesHeading}</h2>${layer.files.map(source).join('')}
    </div>`;
  }

  function modeNotes(mode: AtlasMode) {
    const f = byId(flows, mode.flow);
    return `<div class="notes">
      ${back()}<h1>${mode.title}</h1><p class="lead">${mode.summary}</p>
      ${f ? primary('#flows/' + mode.flow, f.title) : ''}
      ${mode.notes.map(([title, text]) => `<h2>${title}</h2><p>${text}</p>`).join('')}
      <h2>${ui.participantsHeading}</h2><div class="refs">${mode.layers.map(layerLink).join('')}</div>
    </div>`;
  }

  function flowList() {
    return `<div class="notes"><h1>${ui.flowsTitle}</h1>
      <p class="lead">${ui.flowsLead}</p>
      <div class="scenario-list">${flows
        .map((f) =>
          row(
            '#flows/' + f.id,
            byId(layers, f.steps[0][0])?.icon ?? 'route',
            f.title,
            `<small>${ui.stepCount(f.steps.length)}</small>`
          )
        )
        .join('')}</div>
    </div>`;
  }

  function story() {
    const flow = state.flow!;
    const step = state.step;
    const [id, title, copy, signal] = flow.steps[step];
    const last = step === flow.steps.length - 1;
    return `<div class="notes story">
      ${back('#flows', ui.backFlows)}
      <h1>${flow.title}</h1>
      <div class="progress-label"><span>${ui.stepOf(step + 1, flow.steps.length)}</span>${layerLink(id)}</div>
      <div class="segments">${flow.steps
        .map(
          (item, k) =>
            `<button type="button" data-step="${k}" aria-label="${ui.diagram.stepAria(k + 1, item[1])}" title="${item[1]}" class="${k <= step ? 'passed' : ''}" ${k === step ? 'aria-current="step"' : ''}></button>`
        )
        .join('')}</div>
      <section aria-live="polite">
        <h2>${title}</h2><p>${copy}</p>
        <code class="signal ${id}">${signal}</code>
      </section>
      <div class="player">
        ${action('previous', ui.previousStep, 'left', step ? '' : 'disabled')}
        ${action('autoplay', autoplay ? ui.pause : ui.autoplay, autoplay ? 'pause' : 'play')}
        <button type="button" class="primary" data-action="${last ? 'restart' : 'next'}">${last ? ui.restart : ui.next}${icon(last ? 'repeat' : 'arrow', 18)}</button>
      </div>
      <h2>${ui.howToVerify}</h2>${proofLink(flow.proof)}
    </div>`;
  }

  function stage() {
    return `<section class="canvas" aria-label="${ui.stageAria}">
      <div class="switch chrome">
        <button type="button" data-view="stack">${icon('layers', 17)}${ui.viewStack}</button>
        <button type="button" data-view="links">${icon('network', 17)}${ui.viewLinks}</button>
      </div>
      <div class="drawing"><div class="drawing-content"></div></div>
      <div class="hint">${icon('cursor', 17)}<span></span></div>
      <div class="zoom chrome">
        ${action('out', ui.zoomOut, 'minus')}
        <button type="button" data-action="reset" title="${ui.zoomReset}" aria-label="${ui.zoomReset}">100%</button>
        ${action('in', ui.zoomIn, 'plus')}
      </div>
      <div class="enlarge chrome">${action('expand', ui.expand, 'expand')}</div>
    </section>`;
  }

  function illuminate() {
    let ids: string[] = [];
    if (state.layer) ids = [state.layer.id];
    if (state.mode) ids = state.mode.layers;
    if (state.flow) ids = [state.flow.steps[state.step][0]];
    for (const node of document.querySelectorAll('.plate')) {
      const active = ids.includes(node.getAttribute('data-layer') ?? '');
      node.classList.toggle('muted', ids.length > 0 && !active);
      node.classList.toggle('marked', active);
    }
    for (const node of document.querySelectorAll('.exchange')) {
      node.setAttribute(
        'aria-current',
        Number(node.getAttribute('data-step')) === state.step ? 'step' : 'false'
      );
    }
  }

  function zoom(next: number, reset = false) {
    const frame = $('.drawing');
    const content = $<HTMLElement>('.drawing-content');
    if (!frame || !content) return;
    scale = Math.max(0.6, Math.min(2.4, Math.round(next * 10) / 10));
    const limit = (v: number, extent: number) =>
      Math.sign(v) * Math.min(Math.abs(v), Math.max(0, ((scale - 1) * extent) / 2));
    dx = reset ? 0 : limit(dx, frame.clientWidth);
    dy = reset ? 0 : limit(dy, frame.clientHeight);
    frame.classList.toggle('movable', scale > 1);
    content.style.transform = `translate(${dx}px, ${dy}px) scale(${scale})`;
    const resetBtn = $('[data-action=reset]');
    if (resetBtn) resetBtn.textContent = Math.round(scale * 100) + '%';
    const inBtn = $<HTMLButtonElement>('[data-action=in]');
    const outBtn = $<HTMLButtonElement>('[data-action=out]');
    if (inBtn) inBtn.disabled = scale === 2.4;
    if (outBtn) outBtn.disabled = scale === 0.6;
  }

  function redraw() {
    const panel = $('.drawing-content');
    if (!panel) return;
    const current = state.flow ? storyView : view;
    panel.innerHTML =
      current === 'stack'
        ? stackDiagram(compact.matches)
        : state.flow
          ? sequenceDiagram(state.flow, compact.matches)
          : routesDiagram();
    for (const button of document.querySelectorAll('[data-view]')) {
      button.setAttribute('aria-pressed', String(current === button.getAttribute('data-view')));
    }
    const hintSpan = $('.hint span');
    if (hintSpan) {
      hintSpan.textContent =
        current === 'stack'
          ? ui.hintStack
          : state.flow
            ? ui.hintFlow
            : state.mode?.id === 'device'
              ? ui.hintDevice
              : ui.hintRoutes;
    }
    illuminate();
    zoom(1, true);
  }

  function fullScreen() {
    expanded = !expanded;
    page!.classList.toggle('expanded', expanded);
    const enlarge = $('.enlarge');
    if (enlarge) {
      enlarge.innerHTML = expanded
        ? action('expand', ui.collapse, 'collapse')
        : action('expand', ui.expand, 'expand');
      enlarge.querySelector<HTMLButtonElement>('button')?.focus({ preventScroll: true });
    }
    zoom(1, true);
  }

  function setPlayer(playing: boolean) {
    autoplay = playing;
    clearTimeout(timer);
    if (playing) timer = setTimeout(() => chooseStep(state.step + 1, true), 6000);
  }

  function chooseStep(next: number, play = false) {
    if (!state.flow) return;
    const length = state.flow.steps.length;
    state.step = Math.max(0, Math.min(next, length - 1));
    setPlayer(play && state.step < length - 1);
    history.replaceState(null, '', `#flows/${state.flow.id}/${state.step + 1}`);
    syncLocaleHashLinks();
    const focused =
      document.activeElement instanceof HTMLElement && document.activeElement.closest('.reading')
        ? document.activeElement.dataset
        : null;
    const reading = $('.reading');
    if (reading) reading.innerHTML = story();
    illuminate();
    const key = focused?.action;
    if (key || focused?.step !== undefined) {
      const target = key ? `[data-action="${key}"]` : `[data-step="${state.step}"]`;
      const button = $<HTMLButtonElement>(target);
      const nextFocus = button && !button.disabled ? button : $<HTMLButtonElement>('.player .primary');
      nextFocus?.focus({ preventScroll: true });
    }
  }

  function proofs() {
    return `<article class="directory">
      <h1>${ui.checksTitle}</h1>
      <p class="lead">${ui.checksLead}</p>
      <p class="notice">${ui.checksNotice}</p>
      <div id="records">${checks
        .map(
          ({ id, title, detail, path, command, passed }) => `<details class="record check" id="test-${id}">
        <summary>${icon(passed ? 'checks' : 'warning', 21)}<strong>${title}</strong><span class="status ${passed ? 'done' : 'partial'}">${passed ? ui.passedPrefix + passed : ui.noResult}</span>${icon('right', 17)}</summary>
        <div class="record-copy"><p>${detail}</p>${source(path)}
        <div class="command"><code>${command}</code>${action('copy', ui.copyCommand, 'copy')}</div>
        ${flows.filter((f) => f.proof === id).map((f) => flowRow(f.id)).join('')}</div>
      </details>`
        )
        .join('')}</div>
      <h2>${ui.otherWaysTitle}</h2>
      <p>${ui.otherWaysBody}</p>
      ${['specs/tla/README.md', 'docs/diagrams/README.md', 'xtask/src/graph.rs', 'docs/dx.md', 'docs/testing.md'].map(source).join('')}
    </article>`;
  }

  function openRecord(id: string) {
    const item = document.getElementById(id);
    if (!(item instanceof HTMLDetailsElement)) return;
    item.open = true;
    item.querySelector('summary')?.focus({ preventScroll: true });
    item.scrollIntoView({ block: 'center' });
  }

  function syncLocaleHashLinks() {
    const hash = location.hash || '';
    document.querySelectorAll<HTMLAnchorElement>('.relega-locale-switch a').forEach((link) => {
      const baseHref = link.getAttribute('href')?.split('#')[0] ?? '';
      if (baseHref) link.setAttribute('href', baseHref + hash);
    });
  }

  function render() {
    setPlayer(false);
    syncLocaleHashLinks();
    const [route, id, n] = location.hash.slice(1).split('/');
    const section = nav.some(([key]) => key === route) ? route : 'map';
    const layer = route === 'layer' ? (byId(layers, id) ?? null) : null;
    const mode = route === 'mode' ? (byId(modes, id) ?? null) : null;
    const flow = route === 'flows' ? (byId(flows, id) ?? null) : null;
    state = { section, layer, mode, flow, topic: 0, step: 0 };
    if (layer && layer.points[Number(n)]) state.topic = Number(n);
    if (flow && flow.steps[Number(n) - 1]) state.step = Number(n) - 1;
    const heading =
      layer?.title ||
      mode?.title ||
      flow?.title ||
      nav.find(([key]) => key === section)?.[2] ||
      'Atlas';
    document.title = `${heading} · Relega`;
    navEl!.innerHTML = nav
      .map(
        ([key, glyph, label, short]) =>
          `<a href="#${key}" ${key === section ? 'aria-current="page"' : ''}>${icon(glyph, 17)}<span>${label}</span><span class="short">${short}</span></a>`
      )
      .join('');
    expanded = false;
    page!.className = '';
    if (section === 'checks') {
      page!.innerHTML = proofs();
      window.scrollTo(0, 0);
      if (id) openRecord('test-' + id);
    } else {
      const overview = !(layer || mode || section === 'flows');
      const html = layer
        ? layerNotes(layer)
        : mode
          ? modeNotes(mode)
          : flow
            ? story()
            : section === 'flows'
              ? flowList()
              : home();
      page!.className = 'workspace' + (overview ? ' overview' : '') + (flow ? ' walkthrough' : '');
      page!.innerHTML = `<article class="reading">${html}</article>${stage()}`;
      redraw();
      window.scrollTo(0, 0);
      if (layer && state.topic > 0) {
        const current = $<HTMLElement>('.topics details[open]');
        const reading = $('.reading');
        if (current && reading) {
          reading.scrollTop = Math.max(0, current.offsetTop - 88);
          if (compact.matches) current.scrollIntoView({ block: 'center' });
        }
      }
    }
  }

  const index = [
    ...layers.map((l) => [l.title, ui.searchTypes.layer, '#layer/' + l.id, l.sub + ' ' + l.summary]),
    ...modes.map((m) => [m.title, ui.searchTypes.mode, '#mode/' + m.id, m.summary]),
    ...flows.map((f) => [f.title, ui.searchTypes.flow, '#flows/' + f.id, f.steps.flat().join(' ')]),
    ...layers.flatMap((l) =>
      l.points.map(([title, text, path], i) => [title, l.title, `#layer/${l.id}/${i}`, text + ' ' + path])
    ),
    ...checks.map((c) => [c.title, ui.searchTypes.test, '#checks/' + c.id, c.detail + ' ' + c.path]),
  ];

  function search() {
    const query = queryEl!.value.toLowerCase().trim();
    searchIndex = 0;
    searchItems = index
      .map(([title, type, url, extra]) => {
        const low = String(title).toLowerCase();
        const rank =
          low === query
            ? 0
            : low.startsWith(query)
              ? 1
              : low.includes(query)
                ? 2
                : String(extra).toLowerCase().includes(query)
                  ? 3
                  : 4;
        return { title, type, url, rank };
      })
      .filter((item) => item.rank < 4)
      .sort((a, b) => a.rank - b.rank)
      .slice(0, query ? index.length : 9);
    hitsEl!.innerHTML = searchItems.length
      ? searchItems
          .map(
            ({ title, type, url }, i) =>
              `<a href="${url}" class="hit" aria-selected="${i === 0}"><span>${title}</span><small>${type}</small></a>`
          )
          .join('')
      : `<div class="no-results">${ui.searchEmpty}</div>`;
    hitsEl!.scrollTop = 0;
  }

  function showSearch() {
    if (autoplay) chooseStep(state.step);
    queryEl!.value = '';
    search();
    searchDialog!.showModal();
    queryEl!.focus();
  }

  function toast(text: string) {
    clearTimeout(toastTimer);
    toastEl!.textContent = text;
    toastTimer = setTimeout(() => {
      toastEl!.textContent = '';
    }, 2600);
  }

  async function copyCommand(button: HTMLElement) {
    const code = button.previousElementSibling;
    if (!code) return;
    try {
      await navigator.clipboard.writeText(code.textContent ?? '');
      toast(ui.copiedToast);
    } catch {
      const selection = window.getSelection();
      selection?.selectAllChildren(code);
      toast(ui.copyFallbackToast);
    }
  }

  const actions: Record<string, (el: HTMLElement) => void> = {
    'close-search': () => searchDialog!.close(),
    previous: () => chooseStep(state.step - 1),
    next: () => chooseStep(state.step + 1),
    restart: () => chooseStep(0),
    autoplay: () =>
      chooseStep(state.step === state.flow!.steps.length - 1 ? 0 : state.step, !autoplay),
    in: () => zoom(scale + 0.2),
    out: () => zoom(scale - 0.2),
    reset: () => zoom(1, true),
    expand: fullScreen,
    copy: copyCommand,
  };

  let drag: { x: number; y: number; dx: number; dy: number; id: number } | null = null;
  let moved = false;

  page.addEventListener('pointerdown', (e) => {
    if (e.button !== 0) return;
    moved = false;
    if (scale <= 1 || !(e.target instanceof Element) || !e.target.closest('.drawing')) return;
    drag = { x: e.clientX, y: e.clientY, dx, dy, id: e.pointerId };
  });

  page.addEventListener('pointermove', (e) => {
    if (!drag || drag.id !== e.pointerId) return;
    const x = e.clientX - drag.x;
    const y = e.clientY - drag.y;
    if (!moved && Math.abs(x) + Math.abs(y) < 5) return;
    moved = true;
    $('.drawing')?.setPointerCapture(e.pointerId);
    dx = drag.dx + x;
    dy = drag.dy + y;
    zoom(scale);
  });

  for (const eventName of ['pointerup', 'pointercancel']) {
    document.addEventListener(eventName, () => {
      drag = null;
    });
  }

  function follow(url: string) {
    if (location.hash === url) render();
    else location.hash = url;
  }

  document.addEventListener('click', (e) => {
    if (!(e.target instanceof Element)) return;
    const target = e.target.closest('button,a,[data-layer],[data-step]');
    if (!(target instanceof HTMLElement || target instanceof SVGElement)) return;
    const data = target.dataset;
    if (data.action && actions[data.action]) {
      actions[data.action](target as HTMLElement);
    } else if (data.view === 'stack' || data.view === 'links') {
      if (state.flow) storyView = data.view;
      else view = data.view;
      redraw();
    } else if (data.layer) {
      if (!moved) follow('#layer/' + data.layer);
    } else if (data.step !== undefined) {
      if (!moved || !target.closest('.drawing')) chooseStep(Number(data.step));
    } else if (
      target instanceof HTMLAnchorElement &&
      target.getAttribute('href')?.startsWith('#') &&
      !e.metaKey &&
      !e.ctrlKey &&
      !e.shiftKey &&
      !e.altKey
    ) {
      e.preventDefault();
      if (searchDialog.open) searchDialog.close();
      follow(target.hash);
    }
  });

  document.addEventListener('keydown', (e) => {
    if (e.isComposing) return;
    if (
      (e.key.toLowerCase() === 'k' && (e.metaKey || e.ctrlKey)) ||
      (!searchDialog.open && e.key === '/' && document.activeElement?.tagName !== 'INPUT')
    ) {
      e.preventDefault();
      if (!searchDialog.open) showSearch();
      return;
    }
    if (searchDialog.open) {
      if (!searchItems.length || e.target !== queryEl) return;
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const hits = hitsEl.children;
        hits[searchIndex]?.setAttribute('aria-selected', 'false');
        searchIndex = (searchIndex + (e.key === 'ArrowDown' ? 1 : -1) + hits.length) % hits.length;
        hits[searchIndex]?.setAttribute('aria-selected', 'true');
        hits[searchIndex]?.scrollIntoView({ block: 'nearest' });
      } else if (e.key === 'Enter') {
        e.preventDefault();
        searchDialog.close();
        follow(searchItems[searchIndex].url);
      }
      return;
    }
    if (e.target instanceof SVGElement && (e.key === 'Enter' || e.key === ' ')) {
      e.preventDefault();
      if (e.target.dataset.layer) follow('#layer/' + e.target.dataset.layer);
      if (e.target.dataset.step !== undefined) chooseStep(Number(e.target.dataset.step));
    }
    if (e.key === 'Escape') {
      if (expanded) fullScreen();
      else if (state.flow) follow('#flows');
      else if (state.layer || state.mode) follow('#map');
    }
    if (state.flow && !e.altKey && !e.metaKey && ['ArrowLeft', 'ArrowRight'].includes(e.key)) {
      e.preventDefault();
      chooseStep(state.step + (e.key === 'ArrowRight' ? 1 : -1));
    }
  });

  searchDialog.addEventListener('click', (e) => {
    if (e.target === searchDialog) searchDialog.close();
  });
  $('#open-search')?.addEventListener('click', showSearch);
  queryEl.addEventListener('input', search);
  document.querySelectorAll<HTMLElement>('[data-icon]').forEach((el) => {
    const name = el.getAttribute('data-icon');
    if (name) el.innerHTML = icon(name);
  });

  window.addEventListener('hashchange', render);
  window.addEventListener('resize', () => zoom(scale));
  compact.addEventListener('change', redraw);
  render();
}
