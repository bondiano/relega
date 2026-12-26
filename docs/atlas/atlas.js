const $ = selector => document.querySelector(selector)
const byId = (list,id) => list.find(item => item.id === id)
const nav = [
  ['map','layers','Карта системы','Карта'],
  ['flows','route','Сценарии','Сценарии'],
  ['plan','roadmap','План развития','План'],
  ['checks','checks','Проверки','Проверки'],
]
const page = $('#page')
const searchDialog = $('#search')
const compact = matchMedia('(max-width: 700px)')
let state = {flow:null,mode:null,layer:null,topic:0,step:0,section:'map'}
let view = 'stack'
let storyView = 'links'
let scale = 1, dx = 0, dy = 0
let expanded = false
let autoplay = false, timer, toastTimer
let planStatus = '', track = ''
let searchItems = []
let searchIndex = 0

const action = (name,label,glyph,extra='') =>
  `<button type="button" class="icon-button" data-action="${name}" title="${label}" aria-label="${label}" ${extra}>${icon(glyph)}</button>`
const back = (href='#map', text='Карта системы') => `<a class="back" href="${href}">${icon('back',17)}${text}</a>`
const primary = (href,label) => `<a class="primary" href="${href}">${icon('play',18)}${label}</a>`
const row = (href, glyph, title, extra='') => `<a class="link-row" href="${href}"><span class="row-glyph">${icon(glyph,21)}</span><span>${title}</span>${extra}${icon('right',17)}</a>`
const source = path => `<a class="source" href="../../${path}" target="_blank" rel="noopener">${icon(/\.md$/.test(path)?'file':'code',17)}<span>${path}</span>${icon('open',16)}</a>`
const tasks = ids => `<div class="refs">${ids.map(id=>`<a href="#plan/${id}" title="${byId(roadmap,id).title}">${id}</a>`).join('')}</div>`
const flowRow = id => row('#flows/'+id, 'route', byId(flows,id).title)
const proofLink = id => row('#checks/'+id,'checks',byId(checks,id).title)
const layerLink = id => `<a class="layer-link ${id}" href="#layer/${id}">${icon(byId(layers,id).icon,17)}${byId(layers,id).title}</a>`

function home() {
  return `<div class="intro">
      <h1>Архитектура <br>Relega</h1>
      <p class="lead">Как Rust-фреймворк принимает сообщения, управляет состоянием агентов и восстанавливается после сбоев.</p>
      ${primary('#flows/telegram','Путь сообщения')}
    </div>
    <div class="mode-list">
      <h2>Режимы работы</h2>
      ${modes.map(m=>row('#mode/'+m.id,m.icon,m.title)).join('')}
    </div>`
}

function layerNotes(layer) {
  return `<div class="notes ${layer.id}">
    ${back()}
    <h1>${layer.title}</h1>
    <p class="lead">${layer.summary}</p>
    <div class="topics">
      ${layer.points.map(([title,text,path],index) => `<details ${index===state.topic?'open':''}>
        <summary>${title}${icon('plus',18)}</summary>
        <p>${text}</p>${source(path)}
      </details>`).join('')}
    </div>
    <h2>Сценарии</h2>${layer.flows.map(flowRow).join('')}
    <h2>В плане развития</h2>${tasks(layer.tasks)}
    <h2>Проверка</h2>${proofLink(layer.proof)}
    <h2>Файлы проекта</h2>${layer.files.map(source).join('')}
  </div>`
}

function modeNotes(mode) {
  return `<div class="notes">
    ${back()}<h1>${mode.title}</h1><p class="lead">${mode.summary}</p>
    ${primary('#flows/'+mode.flow,byId(flows,mode.flow).title)}
    ${mode.notes.map(([title,text])=>`<h2>${title}</h2><p>${text}</p>`).join('')}
    <h2>Участники</h2><div class="refs">${mode.layers.map(layerLink).join('')}</div>
  </div>`
}

function flowList() {
  return `<div class="notes"><h1>Сценарии</h1>
    <p class="lead">Проследите, где принимается решение и что произойдёт при сбое.</p>
    <div class="scenario-list">${flows.map(f=>row('#flows/'+f.id,byId(layers,f.steps[0][0]).icon,f.title,`<small>${f.steps.length} шаг${f.steps.length<5?'а':'ов'}</small>`)).join('')}</div>
  </div>`
}

function story() {
  const {flow,step} = state
  const [id,title,copy,signal] = flow.steps[step]
  const last = step === flow.steps.length-1
  return `<div class="notes story">
    ${back('#flows','Все сценарии')}
    <h1>${flow.title}</h1>
    <div class="progress-label"><span>Шаг ${step+1} из ${flow.steps.length}</span>${layerLink(id)}</div>
    <div class="segments">${flow.steps.map((item,k)=>`<button type="button" data-step="${k}" aria-label="Шаг ${k+1}. ${item[1]}" title="${item[1]}" class="${k<=step?'passed':''}" ${k===step?'aria-current="step"':''}></button>`).join('')}</div>
    <section aria-live="polite">
      <h2>${title}</h2><p>${copy}</p>
      <code class="signal ${id}">${signal}</code>
    </section>
    <div class="player">
      ${action('previous','Предыдущий шаг','left',step?'':'disabled')}
      ${action('autoplay',autoplay?'Пауза':'Автовоспроизведение',autoplay?'pause':'play')}
      <button type="button" class="primary" data-action="${last?'restart':'next'}">${last?'Сначала':'Дальше'}${icon(last?'repeat':'arrow',18)}</button>
    </div>
    <h2>Как это проверить</h2>${proofLink(flow.proof)}
    ${tasks(flow.tasks)}
  </div>`
}

function stage() {
  return `<section class="canvas" aria-label="Интерактивная схема">
    <div class="switch chrome">
      <button type="button" data-view="stack">${icon('layers',17)}Слои</button>
      <button type="button" data-view="links">${icon('network',17)}Связи</button>
    </div>
    <div class="drawing"><div class="drawing-content"></div></div>
    <div class="hint">${icon('cursor',17)}<span></span></div>
    <div class="zoom chrome">
      ${action('out','Уменьшить','minus')}
      <button type="button" data-action="reset" title="Сбросить масштаб" aria-label="Сбросить масштаб">100%</button>
      ${action('in','Увеличить','plus')}
    </div>
    <div class="enlarge chrome">${action('expand','На весь экран','expand')}</div>
  </section>`
}

function redraw() {
  const panel = $('.drawing-content')
  if(!panel) return
  const current = state.flow ? storyView : view
  panel.innerHTML = current==='stack' ? diagram.stack(compact.matches) :
    state.flow ? sequenceDiagram(state.flow,compact.matches) : routesDiagram()
  for (const button of document.querySelectorAll('[data-view]')) {
    button.setAttribute('aria-pressed',String(current===button.getAttribute('data-view')))
  }
  $('.hint span').textContent = current==='stack' ? 'Выберите слой на схеме' : state.flow ? 'Выберите шаг на схеме' : state.mode?.id==='device' ? 'Прямой вызов на устройстве' : 'Три способа выполнить одну программу'
  illuminate()
  zoom(1,true)
}

function illuminate() {
  let ids = []
  if(state.layer) ids = [state.layer.id]
  if(state.mode) ids = state.mode.layers
  if(state.flow) ids = [state.flow.steps[state.step][0]]
  for(const node of document.querySelectorAll('.plate')) {
    const active = ids.includes(node.getAttribute('data-layer'))
    node.classList.toggle('muted',ids.length>0 && !active)
    node.classList.toggle('marked',active)
  }
  for(const node of document.querySelectorAll('.exchange')) {
    node.setAttribute('aria-current',Number(node.getAttribute('data-step'))===state.step ? 'step':'false')
  }
}

function zoom(next,reset=false) {
  const frame = $('.drawing')
  if(!frame) return
  scale = Math.max(.6, Math.min(2.4, Math.round(next*10)/10))
  const limit = (v,extent) => Math.sign(v) * Math.min(Math.abs(v),Math.max(0,(scale - 1)*extent/2))
  dx = reset ? 0 : limit(dx, frame.clientWidth)
  dy = reset ? 0 : limit(dy, frame.clientHeight)
  frame.classList.toggle('movable',scale>1)
  $('.drawing-content').style.transform = `translate(${dx}px, ${dy}px) scale(${scale})`
  $('[data-action=reset]').textContent = Math.round(scale*100)+'%'
  $('[data-action=in]').disabled = scale===2.4
  $('[data-action=out]').disabled = scale===.6
}

function fullScreen() {
  expanded = !expanded
  page.classList.toggle('expanded',expanded)
  $('.enlarge').innerHTML = expanded ? action('expand','Вернуться к описанию','collapse') : action('expand','На весь экран','expand')
  $('.enlarge button').focus({preventScroll:true})
  zoom(1,true)
}

function setPlayer(playing) {
  autoplay = playing
  clearTimeout(timer)
  if(playing) timer = setTimeout(()=>chooseStep(state.step+1,true),6000)
}

function chooseStep(next,play=false) {
  if (!state.flow) return
  const length = state.flow.steps.length
  state.step = Math.max(0,Math.min(next,length-1))
  setPlayer(play && state.step < length-1)
  history.replaceState(null,'',`#flows/${state.flow.id}/${state.step+1}`)
  const focused = document.activeElement instanceof HTMLElement && document.activeElement.closest('.reading') ? document.activeElement.dataset : null
  $('.reading').innerHTML = story()
  illuminate()
  const key = focused?.action
  if(key || focused?.step !== undefined) {
    const target = key ? `[data-action="${key}"]` : `[data-step="${state.step}"]`
    const button = $(target)
    const nextFocus = button && !button.disabled ? button : $('.player .primary')
    nextFocus.focus({preventScroll:true})
  }
}

function planList() {
  const matches = roadmap.filter(t => (!planStatus || t.status===planStatus) && (!track || t.id.match(/^[A-Z]+/)[0]===track))
  return `<div class="list-count" role="status">Задач в списке · ${matches.length}</div>`+
    (matches.map(({id,title,status,detail,deps,path})=>`<details class="record" id="task-${id}">
      <summary><span class="reference">${id}</span><strong>${title}</strong><span class="status ${status}">${statusNames[status]}</span>${icon('right',17)}</summary>
      <div class="record-copy"><p>${detail}</p>
        ${deps.length ? `<div class="related"><b>Зависимости</b>${tasks(deps)}</div>` : ''}
        ${source(path)}
        ${(taskChecks[id] || []).map(proofLink).join('')}
        ${flows.filter(f=>f.tasks.includes(id)).map(f=>flowRow(f.id)).join('')}
      </div>
    </details>`).join('') || `<div class="no-results">У этого направления нет задач с выбранным статусом.<button class="back" data-action="clear">Сбросить фильтры</button></div>`)
}

function plan() {
  return `<article class="directory">
    <h1>План развития</h1>
    <p class="lead">Задачи, их зависимости и условия готовности. Статусы сверены с кодом и описаниями треков. CL1–CL3 обозначают следующие шаги кластера на этой карте.</p>
    <div class="filters">
      <div class="statuses">${Object.entries({'':'Все',...statusNames}).map(([id,label])=>`<button type="button" data-status="${id}" aria-pressed="${id===planStatus}">${label}</button>`).join('')}</div>
      <select aria-label="Направление" id="track"><option value="">Все направления</option>${Object.entries(trackNames).map(([id,label])=>`<option value="${id}" ${id===track?'selected':''}>${id} · ${label}</option>`).join('')}</select>
    </div>
    <div id="records">${planList()}</div>
    ${source('docs/roadmap-full.md')}
  </article>`
}

function proofs() {
  return `<article class="directory">
    <h1>Проверки</h1>
    <p class="lead">Выборка локальных тестов Relega. Раскройте строку, чтобы увидеть исходник и команду для запуска из корня проекта.</p>
    <p class="notice">Снимок на 26 декабря 2026 года. Проверки используют локальные процессы и модели отказов. Внешние API Telegram и Discord, а также физическая плата ESP32 в этот прогон не входят.</p>
    <div id="records">${checks.map(({id,title,detail,path,command,passed})=>`<details class="record check" id="test-${id}">
      <summary>${icon(passed?'checks':'warning',21)}<strong>${title}</strong><span class="status ${passed?'done':'partial'}">${passed?'Пройдено · '+passed:'Нет результата'}</span>${icon('right',17)}</summary>
      <div class="record-copy"><p>${detail}</p>${source(path)}
      <div class="command"><code>${command}</code>${action('copy','Скопировать команду','copy')}</div>
      ${tasks(Object.keys(taskChecks).filter(key=>taskChecks[key].includes(id)))}
      ${flows.filter(f=>f.proof===id).map(f=>flowRow(f.id)).join('')}</div>
    </details>`).join('')}</div>
    <h2>Другие способы проверки</h2>
    <p>Тесты на Rust проверяют реализацию. Модели TLA+ описывают протокол и его инварианты. Диаграммы D2 показывают последовательности вызовов.</p>
    ${['specs/tla/README.md','docs/diagrams/README.md','xtask/src/graph.rs','docs/dx.md'].map(source).join('')}
  </article>`
}

function openRecord(id) {
  const item = document.getElementById(id)
  if (!(item instanceof HTMLDetailsElement)) return
  item.open = true
  item.querySelector('summary').focus({preventScroll:true})
  item.scrollIntoView({block:'center'})
}

function render() {
  setPlayer(false)
  const [route,id,n] = location.hash.slice(1).split('/')
  const section = nav.some(([key])=>key===route) ? route : 'map'
  const layer = route==='layer' && byId(layers,id)
  const mode = route==='mode' && byId(modes,id)
  const flow = route==='flows' && byId(flows,id)
  state = {section,layer,mode,flow,topic:0,step:0}
  if(layer && layer.points[Number(n)]) state.topic = Number(n)
  if(flow && flow.steps[Number(n)-1]) state.step = Number(n)-1
  const heading = layer?.title || mode?.title || flow?.title || nav.find(([key])=>key===section)[2]
  document.title = heading+' · Relega'
  $('#navigation').innerHTML = nav.map(([key,glyph,label,short])=>`<a href="#${key}" ${key===section?'aria-current="page"':''}>${icon(glyph,18)}<span>${label}</span><span class="short">${short}</span></a>`).join('')
  expanded=false
  page.className = ''
  if(section==='plan'||section==='checks') {
    if(section==='plan' && id) planStatus = track = ''
    page.innerHTML = section==='plan' ? plan() : proofs()
    window.scrollTo(0,0)
    if(id) openRecord((section==='plan'?'task-':'test-')+id)
  } else {
    const overview = !(layer || mode || section==='flows')
    const html = layer ? layerNotes(layer) : mode ? modeNotes(mode) : flow ? story() : section==='flows' ? flowList() : home()
    page.className = 'workspace'+(overview?' overview':'')+(flow?' walkthrough':'')
    page.innerHTML = `<article class="reading">${html}</article>${stage()}`
    redraw()
    window.scrollTo(0,0)
    if(layer && state.topic>0) {
      const current = $('.topics details[open]')
      $('.reading').scrollTop = Math.max(0,current.offsetTop-88)
      if(compact.matches) current.scrollIntoView({block:'center'})
    }
  }
}

function toggleTheme(change) {
  const root = document.documentElement
  const dark = root.dataset.theme === 'dark'
  if(change) root.dataset.theme = dark?'light':'dark'
  const isDark = root.dataset.theme==='dark'
  $('#theme').innerHTML = icon(isDark?'sun':'moon',21)
  $('#theme').title = isDark?'Светлая тема':'Тёмная тема'
  $('#theme').setAttribute('aria-label',$('#theme').title)
  if(change) try {localStorage.setItem('relega.atlas.theme',root.dataset.theme)} catch {}
}

const index = [
  ...layers.map(l=>[l.title,'Слой','#layer/'+l.id,l.sub+' '+l.summary]),
  ...modes.map(m=>[m.title,'Режим','#mode/'+m.id,m.summary]),
  ...flows.map(f=>[f.title,'Сценарий','#flows/'+f.id,f.steps.flat().join(' ')]),
  ...layers.flatMap(l=>l.points.map(([title,text,path],i)=>[title,l.title,`#layer/${l.id}/${i}`,text+' '+path])),
  ...roadmap.map(t=>[t.id+' · '+t.title,'План','#plan/'+t.id,t.detail]),
  ...checks.map(c=>[c.title,'Тест','#checks/'+c.id,c.detail+' '+c.path]),
]
function search() {
  const query = $('#query').value.toLowerCase().trim()
  searchIndex = 0
  searchItems = index.map(([title,type,url,extra]) => {
    const low = String(title).toLowerCase()
    const rank = low===query ? 0 : low.startsWith(query) ? 1 : low.includes(query) ? 2 : String(extra).toLowerCase().includes(query) ? 3 : 4
    return {title,type,url,rank}
  }).filter(item=>item.rank<4).sort((a,b)=>a.rank-b.rank).slice(0,query?index.length:9)
  $('#hits').innerHTML = searchItems.length ? searchItems.map(({title,type,url},i)=>
    `<a href="${url}" class="hit" aria-selected="${i===0}"><span>${title}</span><small>${type}</small></a>`).join('') :
    '<div class="no-results">Ничего не найдено. Попробуйте «очередь», MSG2 или SQLite.</div>'
  $('#hits').scrollTop = 0
}
function showSearch() {
  if (autoplay) chooseStep(state.step)
  $('#query').value = ''
  search()
  searchDialog.showModal()
  $('#query').focus()
}
function toast(text) {
  clearTimeout(toastTimer)
  $('#toast').textContent = text
  toastTimer = setTimeout(()=>{$('#toast').textContent=''},2600)
}

async function copyCommand(button) {
  const code = button.previousElementSibling
  try {
    await navigator.clipboard.writeText(code.textContent)
    toast('Команда скопирована')
  } catch {
    const selection = window.getSelection()
    selection.selectAllChildren(code)
    toast('Команда выделена. Скопируйте её с клавиатуры.')
  }
}

const actions = {
  'close-search':()=>searchDialog.close(),
  previous:()=>chooseStep(state.step-1),
  next:()=>chooseStep(state.step+1),
  restart:()=>chooseStep(0),
  autoplay:()=>chooseStep(state.step===state.flow.steps.length-1 ? 0 : state.step,!autoplay),
  in:()=>zoom(scale+.2),
  out:()=>zoom(scale-.2),
  reset:()=>zoom(1,true),
  expand:fullScreen,
  copy:copyCommand,
  clear:()=>{planStatus=track='';page.innerHTML=plan()},
}

function refreshPlan() {
  history.replaceState(null,'','#plan')
  for (const btn of document.querySelectorAll('[data-status]')) {
    btn.setAttribute('aria-pressed',String(btn.getAttribute('data-status')===planStatus))
  }
  $('#records').innerHTML = planList()
}

let drag, moved = false
page.addEventListener('pointerdown', e=>{
  if (e.button!==0) return
  moved=false
  if(scale<=1 || !e.target.closest('.drawing')) return
  drag = {x:e.clientX, y:e.clientY, dx, dy, id:e.pointerId}
})
page.addEventListener('pointermove', e=>{
  if(!drag || drag.id!==e.pointerId) return
  const x = e.clientX-drag.x, y = e.clientY-drag.y
  if(!moved && Math.abs(x)+Math.abs(y)<5) return
  moved = true
  $('.drawing').setPointerCapture(e.pointerId)
  dx=drag.dx+x
  dy=drag.dy+y
  zoom(scale)
})
for (const event of ['pointerup','pointercancel']) document.addEventListener(event,()=>{drag=null})
function follow(url) {
  if(location.hash===url) render()
  else location.hash=url
}

document.addEventListener('click', e=>{
  if(!(e.target instanceof Element)) return
  const target = e.target.closest('button,a,[data-layer],[data-step]')
  if (!(target instanceof HTMLElement || target instanceof SVGElement)) return
  const data = target.dataset
  if (data.action) actions[data.action](target)
  else if(data.view) {
    if(state.flow) storyView=data.view
    else view=data.view
    redraw()
  } else if(data.layer) {
    if(!moved) follow('#layer/'+data.layer)
  } else if(data.step!==undefined) {if(!moved || !target.closest('.drawing')) chooseStep(Number(data.step))}
  else if(data.status!==undefined) {
    planStatus = data.status
    refreshPlan()
  } else if(target instanceof HTMLAnchorElement && target.matches('a[href^="#"]') && !e.metaKey && !e.ctrlKey && !e.shiftKey && !e.altKey) {
    e.preventDefault()
    if(searchDialog.open) searchDialog.close()
    follow(target.hash)
  }
})
page.addEventListener('change',e=>{
  if(e.target.id==='track') {track=e.target.value;refreshPlan()}
})
document.addEventListener('keydown',e=>{
  if(e.isComposing) return
  if((e.key.toLowerCase()==='k' && (e.metaKey || e.ctrlKey)) || (!searchDialog.open && e.key==='/')) {
    e.preventDefault()
    if(!searchDialog.open) showSearch()
    return
  }
  if(searchDialog.open) {
    if(!searchItems.length || e.target!==$('#query')) return
    if(e.key==='ArrowDown' || e.key==='ArrowUp') {
      e.preventDefault()
      const hits = $('#hits').children
      hits[searchIndex].setAttribute('aria-selected','false')
      searchIndex=(searchIndex+(e.key==='ArrowDown'?1:-1)+hits.length)%hits.length
      hits[searchIndex].setAttribute('aria-selected','true')
      hits[searchIndex].scrollIntoView({block:'nearest'})
    } else if(e.key==='Enter') {
      e.preventDefault()
      searchDialog.close()
      follow(searchItems[searchIndex].url)
    }
    return
  }
  if(e.target instanceof SVGElement && (e.key==='Enter'||e.key===' ')) {
    e.preventDefault()
    if(e.target.dataset.layer) follow('#layer/'+e.target.dataset.layer)
    if(e.target.dataset.step!==undefined) chooseStep(Number(e.target.dataset.step))
  }
  if(e.key==='Escape') {
    if(expanded) fullScreen()
    else if(state.flow) follow('#flows')
    else if(state.layer || state.mode) follow('#map')
  }
  if(state.flow && !e.altKey && !e.metaKey && ['ArrowLeft','ArrowRight'].includes(e.key)) {
    e.preventDefault()
    chooseStep(state.step+(e.key==='ArrowRight'?1:-1))
  }
})

searchDialog.addEventListener('click',e=>{
  if (e.target===searchDialog) searchDialog.close()
})
$('#open-search').addEventListener('click',showSearch)
$('#query').addEventListener('input',search)
$('#theme').addEventListener('click',()=>toggleTheme(true))
document.querySelectorAll('[data-icon]').forEach(el=>{el.innerHTML=icon(el.getAttribute('data-icon'))})
if(!/Mac|iPhone|iPad/.test(navigator.platform)) $('kbd').textContent='Ctrl K'
window.addEventListener('hashchange',render)
window.addEventListener('resize',()=>zoom(scale))
compact.addEventListener('change',redraw)
toggleTheme(false)
render()
