// The same five boundaries drive the exploded view and the routing view.
// Project a square onto the two axes of the board, keeping labels upright.
const diagram = (() => {
  const projection = 'matrix(1 .435 -1 .435 0 0)'
  const repeat = (count, draw) => Array.from({length: count}, (_, i) => draw(i)).join('')
  const palette = [
    ['#e3f3ff','#98cfff','#5eacff','#277aec','#1452ce'],
    ['#f1eaff','#cfbbff','#ad8afa','#8959ea','#6231c3'],
    ['#dcfff6','#86ead7','#4cd2b9','#13aa94','#00766f'],
    ['#fff5dc','#ffdc90','#ffbd5b','#f99027','#cf5704'],
    ['#ffedf0','#ffb9c9','#ff90a4','#f15b7d','#c02c58'],
  ]
  function gradient(id, colors, direction = '') {
    return `<linearGradient id="${id}" ${direction}>${colors.map((color,i) =>
      `<stop offset="${i/(colors.length-1)}" stop-color="${color}"/>`).join('')}</linearGradient>`
  }
  function defs() {
    return `<defs>
      <filter id="plate-shadow" x="-35%" y="-50%" width="170%" height="220%"><feGaussianBlur stdDeviation="13"/></filter>
      <filter id="part-shadow" x="-40%" y="-60%" width="180%" height="240%"><feGaussianBlur stdDeviation="4"/></filter>
      ${palette.map(([ice,light,base,deep,dark], i) =>
        gradient('surface'+i, [ice,light,base,light], 'x1="0" y1="0" x2=".77" y2="1"') +
        gradient('rim'+i, [light,deep,base,light,base,dark,deep,base,light]) +
        gradient('side'+i, [deep,base,deep,dark,deep]) +
        gradient('tile'+i, ['#ffffff',ice,light],'x2=".6" y2="1"')).join('')}
      <pattern id="grid" width="18" height="18" patternUnits="userSpaceOnUse">
        <path d="M0 18V0H18" stroke="white" opacity=".27" stroke-width="1" fill="none"/>
      </pattern>
    </defs>`
  }
  const square = (w, r, attrs) => `<rect x="${-w/2}" y="${-w/2}" width="${w}" height="${w}" rx="${r}" ${attrs}/>`

  function board(i) {
    const [,light,base,deep,dark] = palette[i]
    const path = 'M-213-7Q-229 0-213 7L-17 92Q0 99 17 92L213 7Q229 0 213-7L17-92Q0-99-17-92Z'
    const edge = 'M-221 0Q-221 3.5-213 7L-17 92Q0 99 17 92L213 7Q221 3.5 221 0'
    return `<path d="${path}" transform="translate(0 42) scale(.99 1)" filter="url(#plate-shadow)" fill="${dark}" opacity="${i===4 ? .19 : .25}"/>
      <path d="${edge}v19q0 3.5-8 7L17 111q-17 7-34 0L-213 26q-8-3.5-8-7Z"
          fill="url(#rim${i})" stroke="${deep}" stroke-width="1"/>
      <path d="${edge}" transform="translate(0 16)" stroke="${dark}" fill="none" stroke-width="1.5" opacity=".42"/>
      <path d="${edge}" transform="translate(0 13)" stroke="white" fill="none" stroke-width="1" opacity=".75"/>
      <path d="${path}" fill="url(#surface${i})" stroke="${deep}" stroke-width="1.15"/>
      <path d="${path}" transform="scale(.994 .986)" fill="none" stroke="white" stroke-width="2.2" opacity=".9"/>
      <g transform="${projection}">
        ${square(210, 11, 'fill="url(#grid)" stroke="white" stroke-width="1.2" opacity=".75"')}
        ${square(202, 9, `fill="none" stroke="${deep}" stroke-dasharray="2 4" opacity=".48"`)}
        ${repeat(4,n => `<g transform="rotate(${90*n})">
          <circle cx="92" cy="92" r="5" fill="${deep}" stroke="white" stroke-width="1.6"/>
          <circle cx="92" cy="92" r="2" fill="${light}"/>
          ${repeat(3,j=>`<path d="M${-40+9*j} -99v7" stroke="${deep}" stroke-width="3" opacity=".6"/>`)}
          <g fill="none" stroke="#fff" stroke-width="1.6" opacity=".9">
            <path d="M-94-80v19l15 15v20l17 17h12M-84-83v14l14 14v21l19 18M-79-19l-15-15v-13"/>
            <circle cx="-94" cy="-80" r="3" fill="${base}"/><circle cx="-84" cy="-83" r="3" fill="${base}"/>
            <circle cx="-79" cy="-19" r="2.4" fill="${base}"/>
          </g>
          <path d="M-90-65v7l14 14v15l12 12M-66-82v22l8 8" stroke="${deep}" fill="none" opacity=".45"/>
        </g>`)}
      </g>
      <g transform="matrix(1 .435 0 1 -184 26)" fill="${dark}">
        ${repeat(5,n=>`<rect x="${n*7}" y="1" width="3" height="6" rx="1.3" opacity=".8"/>`)}
        <rect x="110" y="0" width="25" height="7" rx="2" opacity=".7"/>
        <path d="M114 3h16" stroke="${light}" stroke-width="2"/>
      </g>
      <g transform="matrix(1 -.435 0 1 152 39)">
        ${repeat(3,n=>`<circle cx="${n*10}" cy="3" r="3" fill="#fff" stroke="${deep}"/>`)}
      </g>`
  }

  // Side walls are painted behind the lifted face, in screen coordinates.
  function tile(i, x, y, w, h, content='', dark=false) {
    const r = Math.min(7,w/5)
    const face = (tone,stroke) => square(w, r, `fill="${tone}" stroke="${stroke}" stroke-width="1.6"`)
    return `<g transform="translate(${x} ${y-h})">
      <g transform="translate(0 ${h+4}) ${projection}" filter="url(#part-shadow)" opacity=".37">${face(palette[i][4],'none')}</g>
      <g transform="translate(0 ${h}) ${projection}">${face(palette[i][4],palette[i][4])}</g>
      <path d="M${3-w} 0H${w-3}v${h}l${3-w} ${w*.435-1}l${3-w} ${1-w*.435}Z" fill="url(#side${i})"/>
      <g transform="${projection}">${face(`url(#${dark?'side':'tile'}${i})`, '#fff')}${content}</g>
    </g>`
  }

  function channels() {
    const symbols = [
      '<path d="m-20-15 24-7 17 15v22l-26 7-16-14zm0 0L-4 0l25-7M-4 0v22" fill="none" stroke="currentColor" stroke-width="4"/>',
      '<path d="M-23-1 22-20 12 20-2 9l-7 6 1-10L14-13-12 3Z" fill="currentColor"/>',
      '<g fill="none" stroke="currentColor" stroke-width="3.3"><circle r="19"/><ellipse rx="9" ry="19"/><path d="M-19 0h38M-15-11h30M-15 11h30"/></g>',
      '<path d="M-13 12c-1-2-2-2-1-3 10 5 18 5 28 0 1 1 0 1-1 3l-5 2 3 5q8-1 13-7-1-17-9-26l-9-3-2 4h-8l-2-4-10 3q-7 9-8 26l13 7 3-5Z" fill="currentColor"/><g fill="white"><ellipse cx="-8" cy="2" rx="4" ry="5"/><ellipse cx="8" cy="2" rx="4" ry="5"/></g>',
    ]
    return [[0,-37],[-88,1],[88,1],[0,39]].map(([x,y],j) =>
      tile(0,x,y,71,12,`<g color="#216fe0">${symbols[j]}</g>`)).join('')
  }
  function queues() {
    // Separate lanes with one active work item per key.
    return `<g transform="${projection}">
      ${repeat(3,n=>`<rect x="-58" y="${-47+42*n}" width="132" height="28" rx="13" fill="#8353d7" opacity=".52" stroke="white" stroke-width="2"/>`)}
    </g>`+repeat(3,n=>repeat(4,k=>{
      const a = k*31-40, b = 42*n-33
      return tile(1,a-b,(a+b)*.435,22,10,k===3?'<path d="m-3-5 7 5-7 5Z" fill="white"/>':'',k===3)
    }))
  }
  function chip() {
    return `<g transform="translate(0 18) ${projection}">
      ${repeat(4,k=>`<g transform="rotate(${90*k})">${repeat(7,n=>
        `<path d="M${-28+9*n} -36v-14" stroke="#087e79" stroke-width="5"/><path d="M${-28+9*n} -38v-14" stroke="#f0fffc" stroke-width="3"/>`
      )}</g>`)}
      </g>`+tile(2,0,20,78,13,'',true)+tile(2,0,6,56,8,
        '<path fill="#00897b" d="M-19-9 0-18 19-9 0 0ZM-19-3 0 6 19-3v6L0 12-19 3ZM-19 8 0 17 19 8v5L0 22-19 13Z"/>')
  }
  function storage() {
    return [-80,80,0].map((x,n)=>`<g transform="translate(${x} ${n===2?52:14})">
      <ellipse cx="0" cy="4" rx="36" ry="16" fill="#bb5e00" opacity=".34" filter="url(#part-shadow)"/>
      ${repeat(3,j=>`<g transform="translate(0 ${-13*j})">
        <path d="M-34-12v11a34 14 0 0 0 68 0v-11" fill="url(#rim3)" stroke="#fff" stroke-width="1.3"/>
        <ellipse cy="-12" rx="34" ry="14" fill="url(#tile3)" stroke="#fff" stroke-width="1.4"/>
        <circle cx="15" cy="6" r="1.85" fill="white"/>
      </g>`)}
    </g>`).join('')
  }
  function cluster() {
    return `<path d="M-92-2H92L0 50Z" fill="none" stroke="#c92a5d" stroke-width="6"/><path d="M-92-2H92L0 50Z" fill="none" stroke="white" stroke-width="2.5"/>` +
      [-92,92,0].map(x=>repeat(2,j=>tile(4,x,(x?1:51)-18*j,44,15,
        square(28,4,'fill="none" stroke="#ed5484" stroke-width="1.8"'))+
        `<path d="M${x-31} ${(x?1:51)-18*j-5+13}l9 4" stroke="white" stroke-width="3" stroke-linecap="round"/>`
      )).join('')
  }

  function label(layer,i,compact) {
    const sign = i%2 ? -1 : 1
    const start = compact ? 148 : 181
    const end = compact ? 247 : 282
    const lift = compact ? 0 : -20
    const dy = compact ? 15 : -4
    const x = (end+13)*sign
    return `<g class="label" transform="translate(0 ${dy})" text-anchor="${sign===1?'start':'end'}">
      <path d="M${sign*start} 0h${sign*35}l${sign*28} ${lift}H${sign*end}" stroke="currentColor" fill="none" stroke-width="1.7"/>
      <circle cx="${sign*start}" r="6.8" fill="currentColor" stroke="white" stroke-width="2.5"/>
      <rect x="${sign===1 ? end : -475}" y="-53" width="${475-end}" height="79" fill="transparent"/>
      <text x="${x}" y="${lift+1}" class="label-title">${layer.title}</text>
      <text x="${x}" y="${lift+29}" class="label-code">${layer.sub}</text>
    </g>`
  }

  function stack(compact) {
    const parts = [channels,queues,chip,storage,cluster]
    const pitch = compact ? 175 : 138
    const center = 480
    const height = 4*pitch+276
    const output = layers.map((layer,i)=>`<g transform="translate(${center} ${122+i*pitch})">
      <g data-layer="${layer.id}" class="plate ${layer.id}" role="link" tabindex="0" aria-label="${layer.title}">
        <g class="assembly">${board(i)}${parts[i]()}</g>
        ${label(layer,i,compact)}
      </g>
    </g>`)
    return `<svg class="stack${compact?' compact':''}" viewBox="0 0 960 ${height}" aria-label="Пять слоёв архитектуры">
      ${defs()}
      ${[283,480,677].map(x=>`<path d="M${x} 94v${4*pitch+94}" class="guide"/>`).join('')}
      ${output.reverse().join('')}
    </svg>`
  }

  return {stack}
})()

// Separate hosts share the core. Lines describe execution paths rather than dependencies.
function routesDiagram() {
  const node = (layer,x,y,title,desc) => `<g transform="translate(${x} ${y})" class="plate ${layer.id}" data-layer="${layer.id}" role="link" tabindex="0" aria-label="${title}">
    <rect x="-112" y="-62" width="224" height="124" rx="18" stroke="currentColor" stroke-width="2" class="node-bg"/>
    <g transform="translate(-13 -44)">${icon(layer.icon,26)}</g>
    <text class="label-title" y="12">${title}</text><text class="label-code" y="39">${desc}</text></g>`
  if (state.mode?.id==='device') {
    return `<svg class="graph" viewBox="0 0 800 630" aria-label="Вызов без Tokio" text-anchor="middle">
      <g class="branches" fill="none" stroke-width="2.5">
        <path d="M400 156v89m-10-10 10 10 10-10M400 389v79m-10-10 10 10 10-10"/>
      </g>
      ${node(layers[0],400,88,'Прошивка','Команда Visit')}
      ${node(layers[2],400,318,'Entity','Состояние и ID')}
      ${node(layers[2],400,543,'Агрегат','decide → evolve')}
    </svg>`
  }
  return `<svg class="graph" viewBox="0 0 800 630" aria-label="Три пути от адаптера к программе" text-anchor="middle">
    <defs><marker id="arrow" markerWidth="7" markerHeight="7" refX="5" refY="3" orient="auto-start-reverse"><path d="M0 0L6 3 0 6Z" fill="context-stroke"/></marker></defs>
    <g class="branches" fill="none" stroke-width="2.5" marker-end="url(#arrow)">
      <path d="M400 155v99"/><path d="M400 194H162q-20 0-20 20v40"/><path d="M400 194h238q20 0 20 20v40"/>
      <path d="M400 382v92" marker-start="url(#arrow)"/><path d="M142 382v54q0 20 20 20h150v18" marker-start="url(#arrow)"/><path d="M658 382v54q0 20-20 20H488v18" marker-start="url(#arrow)"/>
    </g>
    ${node(layers[0],400,88,'Адаптер','Событие и ключ')}
    ${node(layers[1],142,318,'Registry','Очередь FIFO')}
    ${node(layers[3],400,318,'DurableHost','Журнал SQLite')}
    ${node(layers[4],658,318,'Кластер','Журнал реплик')}
    ${node(layers[2],400,543,'Программа','Правила и состояние')}
  </svg>`
}

function sequenceDiagram(flow, narrow) {
  const {actors,arrows} = exchanges[flow.id]
  if(narrow) return `<ol class="exchange-list">${arrows.map(([from,to,message],i) =>
    `<li><button type="button" data-step="${i}" class="exchange ${flow.steps[i][0]}">
      <b>${i+1}</b><span>${actors[from]} → ${actors[to]}<strong>${message}</strong></span>
    </button></li>`).join('')}</ol>`
  const gap = 640/(actors.length-1)
  const x = n => 120+n*gap
  const height = 145 + arrows.length*88
  return `<svg class="sequence" viewBox="0 0 860 ${height}" text-anchor="middle" aria-label="Последовательность взаимодействий">
    ${actors.map((name,i)=>`<path d="M${x(i)} 80V${height-25}" class="guide"/>
      <rect x="${x(i)-90}" y="10" width="180" height="62" rx="14" class="participant"/>
      <text x="${x(i)}" y="49" class="label-title">${name}</text>`).join('')}
    ${arrows.map(([a,b,label],i)=>{
      const sign = Math.sign(b-a)
      const end = x(b)-sign*5
      const center = (x(a)+x(b))/2
      return `<g class="exchange ${flow.steps[i][0]}" data-step="${i}" transform="translate(0 ${155+i*88})" role="button" aria-label="Шаг ${i+1}. ${label}" tabindex="0">
        <rect class="lane" x="6" y="-57" width="848" height="80" rx="16"/>
        <circle class="number" cx="47" cy="-17" r="18"/><text x="47" y="-10" class="index">${i+1}</text>
        <path class="connector" d="M${x(a)} 0H${end}" stroke="currentColor" stroke-width="2.5"/>
        <circle cx="${x(a)}" r="6" fill="currentColor"/>
        <path d="M${end} 0l${-15*sign} -8v16Z" fill="currentColor"/>
        <text class="message" x="${center}" y="-18">${label}</text>
      </g>`
    }).join('')}
  </svg>`
}
