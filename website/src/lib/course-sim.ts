import { COURSE_DATA, type CourseLesson, type LessonId } from './course-data';
import { readCourseProgress, toggleDistributedLessonComplete } from './course-progress';
import { formatCourseText } from './course-rich-text';
import { escapeHtml } from './rich-text';
import { syncLocaleHashLinks, withBase, type Locale } from './site';

interface SimNode {
  id: string;
  idx: number;
  side: 'left' | 'right';
  x: number;
  y: number;
  alive: boolean;
  echoCount: number;
  ids: string[];
  broadcastSet: number[];
  gCounter: number[];
  replicatedLog: Array<{ offset: number; val: string }>;
  kvX: number | null;
  kvVersion: number;
}

interface Packet {
  id: number;
  from: number;
  to: number;
  label: string;
  color: string;
  progress: number;
  dropped: boolean;
  onArrive?: () => void;
}

interface WireEntry {
  kind: 'ok' | 'drop' | 'warn' | 'info';
  tag: string;
  msg: string;
}

const NODE_COORDS: Array<[number, number, 'left' | 'right']> = [
  [125, 118, 'left'],  // n0
  [125, 294, 'left'],  // n1
  [378, 84,  'right'], // n2
  [485, 206, 'right'], // n3
  [378, 328, 'right'], // n4
];

const EDGES: Array<[number, number]> = [
  [0, 1], [0, 2], [1, 4], [2, 3], [3, 4], [2, 4], [1, 2], [0, 4],
];

export function mountCourse(locale: Locale) {
  const bundle = COURSE_DATA[locale];
  const { lessons, ui } = bundle;
  const isRu = locale === 'ru';
  const hubUrl = isRu ? withBase('/ru/course/') : withBase('/course/');
  const observerUrl = isRu ? withBase('/ru/course/observer/') : withBase('/course/observer/');
  const archBase = isRu ? withBase('/ru/atlas/') : withBase('/atlas/');
  const clusterDocs = isRu ? withBase('/ru/docs/cluster/') : withBase('/docs/cluster/');

  const root = document.getElementById('course-app');
  if (!root) return;

  let highlightedCode: Record<string, { protocol: string; relega: string }> = {};
  try {
    const raw = document.getElementById('course-highlighted-code')?.textContent;
    if (raw) highlightedCode = JSON.parse(raw);
  } catch {}

  let currentLessonId: LessonId = 'echo';
  let partitioned = false;
  let strictMode = false; // for Lesson 06 CAP comparison
  let msgCount = 0;
  let nextVal = 10;
  let nextLogSeq = 0;
  let nextPacketId = 1;
  let anomalyDetected = false;
  let nodes: SimNode[] = [];
  let packets: Packet[] = [];
  let wireLog: WireEntry[] = [];
  let rafId = 0;

  function makeNodes(): SimNode[] {
    return NODE_COORDS.map(([x, y, side], idx) => ({
      id: `n${idx}`,
      idx,
      side,
      x,
      y,
      alive: true,
      echoCount: 0,
      ids: [],
      broadcastSet: [],
      gCounter: [0, 0, 0, 0, 0],
      replicatedLog: [],
      kvX: 0,
      kvVersion: 0,
    }));
  }

  function resetSim(announce = true) {
    nodes = makeNodes();
    packets = [];
    partitioned = false;
    msgCount = 0;
    nextVal = 10;
    nextLogSeq = 0;
    anomalyDetected = false;
    wireLog = announce
      ? [
          {
            kind: 'info',
            tag: 'READY',
            msg: isRu
              ? 'Кластер из 5 узлов (n0–n4) запущен. Отправьте запрос или переключите рубильник сети.'
              : '5-node cluster (n0–n4) initialized. Fire a request or flip the partition breaker.',
          },
        ]
      : [];
  }

  function log(kind: WireEntry['kind'], tag: string, msg: string) {
    wireLog.unshift({ kind, tag, msg });
    if (wireLog.length > 26) wireLog.pop();
  }

  function canCommunicate(a: number, b: number): boolean {
    if (!nodes[a].alive || !nodes[b].alive) return false;
    if (partitioned && nodes[a].side !== nodes[b].side) return false;
    return true;
  }

  function emitPacket(
    from: number,
    to: number,
    label: string,
    color: string,
    onArrive?: () => void
  ) {
    msgCount += 1;
    const dropped = !canCommunicate(from, to);
    packets.push({
      id: nextPacketId++,
      from,
      to,
      label,
      color: dropped ? '#cf4520' : color,
      progress: 0,
      dropped,
      onArrive: dropped ? undefined : onArrive,
    });
    if (dropped) {
      log(
        'drop',
        'DROP',
        isRu
          ? `${nodes[from].id} ✕ ${nodes[to].id}: пакет «${label}» потерян (${!nodes[to].alive ? 'узел офлайн' : 'разрыв сети'})`
          : `${nodes[from].id} ✕ ${nodes[to].id}: packet "${label}" dropped (${!nodes[to].alive ? 'node offline' : 'partition'})`
      );
    }
    ensureLoop();
  }

  function activeLesson(): CourseLesson {
    return lessons.find((l) => l.id === currentLessonId) ?? lessons[0];
  }

  function handlePrimaryAction() {
    const id = currentLessonId;
    if (id === 'echo') {
      const n0 = nodes[0];
      if (!n0.alive) {
        log('drop', 'TIMEOUT', isRu ? 'c1 → n0: узел n0 выключен — ответа echo_ok нет!' : 'c1 → n0: node n0 is down — echo_ok timed out!');
      } else {
        n0.echoCount += 1;
        const seq = n0.echoCount;
        emitPacket(0, 1, `echo_ok #${seq}`, '#1d4e89');
        log('ok', 'ECHO_OK', `c1 → n0: echo("hello") → echo_ok(in_reply_to=${seq})`);
      }
    } else if (id === 'unique-ids') {
      const aliveNodes = nodes.filter((n) => n.alive);
      if (!aliveNodes.length) {
        log('drop', 'ALL DOWN', isRu ? 'Все узлы выключены!' : 'All nodes are offline!');
      } else {
        // Generate on one left + one right alive node simultaneously to prove zero coordination!
        const picks = [
          aliveNodes.find((n) => n.side === 'left'),
          aliveNodes.find((n) => n.side === 'right'),
        ].filter(Boolean) as SimNode[];
        picks.forEach((n) => {
          const genId = `${n.id}-e1-${String(n.ids.length + 1).padStart(3, '0')}`;
          n.ids.push(genId);
          log('ok', 'GEN_OK', `${n.id} → client: id="${genId}" (${partitioned ? 'partitioned' : 'local'})`);
        });
      }
    } else if (id === 'broadcast') {
      triggerBroadcast(0);
    } else if (id === 'g-counter') {
      triggerGCounterAdd(0, 5);
    } else if (id === 'replicated-log') {
      triggerLogAppend(3);
    } else if (id === 'transactions') {
      triggerTxn(0, 10);
    }
    updateLivePanels();
  }

  function handleSecondaryAction() {
    const id = currentLessonId;
    if (id === 'broadcast') {
      triggerBroadcast(3);
    } else if (id === 'g-counter') {
      triggerGCounterAdd(3, 3);
    } else if (id === 'replicated-log') {
      triggerLogAppend(0);
    } else if (id === 'transactions') {
      triggerTxn(3, 20);
    }
    updateLivePanels();
  }

  function triggerBroadcast(originIdx: number) {
    const origin = nodes[originIdx];
    if (!origin.alive) {
      log('drop', 'OFFLINE', `${origin.id} ${isRu ? 'выключен' : 'is offline'}`);
      return;
    }
    nextVal += 13;
    const val = nextVal;
    origin.broadcastSet.push(val);
    log('info', 'BROADCAST', `${origin.id}: broadcast(${val}) → gossip`);
    for (let j = 0; j < nodes.length; j++) {
      if (j === originIdx) continue;
      emitPacket(originIdx, j, `gossip[${val}]`, '#1d4e89', () => {
        if (!nodes[j].broadcastSet.includes(val)) {
          nodes[j].broadcastSet.push(val);
          nodes[j].broadcastSet.sort((a, b) => a - b);
        }
        updateLivePanels();
      });
    }
  }

  function triggerGCounterAdd(originIdx: number, delta: number) {
    const origin = nodes[originIdx];
    if (!origin.alive) {
      log('drop', 'OFFLINE', `${origin.id} ${isRu ? 'выключен' : 'is offline'}`);
      return;
    }
    origin.gCounter[originIdx] += delta;
    const snap = [...origin.gCounter];
    const localSum = snap.reduce((a, b) => a + b, 0);
    log('ok', 'CRDT_ADD', `${origin.id}: add(+${delta}) → local sum = ${localSum}`);
    for (let j = 0; j < nodes.length; j++) {
      if (j === originIdx) continue;
      emitPacket(originIdx, j, `merge(+${delta})`, '#146a5d', () => {
        for (let k = 0; k < 5; k++) {
          nodes[j].gCounter[k] = Math.max(nodes[j].gCounter[k], snap[k]);
        }
        updateLivePanels();
      });
    }
  }

  function triggerLogAppend(originIdx: number) {
    const origin = nodes[originIdx];
    if (!origin.alive) {
      log('drop', 'OFFLINE', `${origin.id} ${isRu ? 'выключен' : 'is offline'}`);
      return;
    }
    const reachable = nodes.filter((n) => canCommunicate(originIdx, n.idx));
    const quorumNeeded = 3; // majority of 5
    if (reachable.length < quorumNeeded) {
      for (const peer of nodes) {
        if (peer.idx !== originIdx) emitPacket(originIdx, peer.idx, 'Prepare?', '#cf4520');
      }
      log(
        'drop',
        'NO_QUORUM',
        isRu
          ? `${origin.id} видит только ${reachable.length}/5 узлов (нужно ≥3). Запись отклонена — история не раздвоилась!`
          : `${origin.id} reaches only ${reachable.length}/5 voters (need ≥3). Write refused — log safety preserved!`
      );
      return;
    }
    const offset = nextLogSeq++;
    const entry = { offset, val: `ord#${100 + offset}` };
    log(
      'ok',
      `PAXOS #${offset}`,
      isRu
        ? `${origin.id} собрал кворум ${reachable.length}/5 fsync → зафиксирован offset #${offset} (${entry.val})`
        : `${origin.id} reached ${reachable.length}/5 fsync quorum → committed offset #${offset} (${entry.val})`
    );
    origin.replicatedLog.push(entry);
    for (const peer of nodes) {
      if (peer.idx === originIdx) continue;
      emitPacket(originIdx, peer.idx, `Accept #${offset}`, '#b47b19', () => {
        if (!nodes[peer.idx].replicatedLog.some((e) => e.offset === offset)) {
          nodes[peer.idx].replicatedLog.push(entry);
          nodes[peer.idx].replicatedLog.sort((a, b) => a.offset - b.offset);
        }
        updateLivePanels();
      });
    }
  }

  function triggerTxn(originIdx: number, writeVal: number) {
    const origin = nodes[originIdx];
    if (!origin.alive) {
      log('drop', 'OFFLINE', `${origin.id} ${isRu ? 'выключен' : 'is offline'}`);
      return;
    }
    const reachable = nodes.filter((n) => canCommunicate(originIdx, n.idx));
    if (strictMode) {
      // CP / Strict Serializable (Relega Paxos)
      if (reachable.length < 3) {
        for (const peer of nodes) {
          if (peer.idx !== originIdx) emitPacket(originIdx, peer.idx, `txn w(x=${writeVal})?`, '#cf4520');
        }
        log(
          'drop',
          'CP ABORT',
          isRu
            ? `Strict Serializable: ${origin.id} в меньшинстве (${reachable.length}/5) — транзакция w(x=${writeVal}) безопасно отменена!`
            : `Strict Serializable: ${origin.id} in minority (${reachable.length}/5) — txn w(x=${writeVal}) safely aborted!`
        );
        return;
      }
      const nextVer = Math.max(...reachable.map((n) => n.kvVersion)) + 1;
      origin.kvX = writeVal;
      origin.kvVersion = nextVer;
      log(
        'ok',
        `CP COMMIT v${nextVer}`,
        isRu
          ? `Кворум ${reachable.length}/5 зафиксировал w(x=${writeVal}) строго сериализуемо (0 аномалий).`
          : `Quorum ${reachable.length}/5 committed w(x=${writeVal}) strictly serializably (0 anomalies).`
      );
      for (const peer of nodes) {
        if (peer.idx === originIdx) continue;
        emitPacket(originIdx, peer.idx, `commit x=${writeVal}`, '#146a5d', () => {
          nodes[peer.idx].kvX = writeVal;
          nodes[peer.idx].kvVersion = nextVer;
          updateLivePanels();
        });
      }
    } else {
      // AP / Total Availability (weak isolation)
      origin.kvX = writeVal;
      origin.kvVersion += 1;
      log(
        'warn',
        'AP COMMIT',
        isRu
          ? `Total Availability: ${origin.id} локально принял w(x=${writeVal}) без кворума${partitioned ? ' (риск конфликта при слиянии!)' : ''}.`
          : `Total Availability: ${origin.id} committed w(x=${writeVal}) locally${partitioned ? ' (divergence risk on heal!)' : ''}.`
      );
      for (const peer of nodes) {
        if (peer.idx === originIdx) continue;
        emitPacket(originIdx, peer.idx, `async x=${writeVal}`, '#b47b19', () => {
          nodes[peer.idx].kvX = writeVal;
          nodes[peer.idx].kvVersion = Math.max(nodes[peer.idx].kvVersion, origin.kvVersion);
          updateLivePanels();
        });
      }
      // Check split divergence
      const distinctX = new Set(nodes.filter((n) => n.alive).map((n) => n.kvX));
      if (partitioned && distinctX.size > 1) anomalyDetected = true;
    }
  }

  function healAndSync() {
    partitioned = false;
    log(
      'info',
      'HEAL',
      isRu
        ? 'Рубильник замкнут! Запускаем синхронизацию (anti-entropy / catch-up) между сегментами…'
        : 'Partition breaker closed! Running anti-entropy / log catch-up across healed links…'
    );

    // Sync broadcast union
    const allVals = Array.from(new Set(nodes.flatMap((n) => n.broadcastSet))).sort((a, b) => a - b);
    // Sync CRDT G-Counter vector max
    const maxVec = [0, 1, 2, 3, 4].map((k) => Math.max(...nodes.map((n) => n.gCounter[k])));
    // Sync replicated committed log union
    const maxLog = nodes.reduce((best, n) => (n.replicatedLog.length > best.length ? n.replicatedLog : best), nodes[0].replicatedLog);

    if (currentLessonId === 'broadcast' && allVals.length) {
      emitPacket(0, 3, `sync[${allVals.length}]`, '#1d4e89', () => {
        nodes.forEach((n) => { if (n.alive) n.broadcastSet = [...allVals]; });
        log('ok', 'CONVERGED', isRu ? `Все живые узлы сошлись к множеству [${allVals.join(', ')}].` : `All live nodes converged to [${allVals.join(', ')}].`);
        updateLivePanels();
      });
      emitPacket(3, 0, `sync[${allVals.length}]`, '#1d4e89');
    } else if (currentLessonId === 'g-counter' && maxVec.some((v) => v > 0)) {
      emitPacket(0, 3, `CRDT merge`, '#146a5d', () => {
        nodes.forEach((n) => { if (n.alive) n.gCounter = [...maxVec]; });
        const sum = maxVec.reduce((a, b) => a + b, 0);
        log('ok', 'CRDT MERGED', isRu ? `Все узлы сошлись к точной сумме G-Counter = ${sum}!` : `All nodes converged to exact G-Counter sum = ${sum}!`);
        updateLivePanels();
      });
      emitPacket(3, 0, `CRDT merge`, '#146a5d');
    } else if (currentLessonId === 'replicated-log' && maxLog.length) {
      emitPacket(3, 0, `InstallLog(${maxLog.length})`, '#b47b19', () => {
        nodes.forEach((n) => { if (n.alive) n.replicatedLog = maxLog.map((x) => ({ ...x })); });
        log('ok', 'CAUGHT UP', isRu ? `Отстающие узлы догнали единый кворумный лог (${maxLog.length} записей).` : `Lagging nodes caught up to the single quorum log (${maxLog.length} entries).`);
        updateLivePanels();
      });
      emitPacket(3, 1, `InstallLog(${maxLog.length})`, '#b47b19');
    } else if (currentLessonId === 'transactions') {
      const distinct = Array.from(new Set(nodes.filter((n) => n.alive).map((n) => n.kvX)));
      if (!strictMode && distinct.length > 1) {
        anomalyDetected = true;
        const winner = nodes[3].kvX;
        emitPacket(3, 0, `LWW x=${winner}`, '#cf4520', () => {
          nodes.forEach((n) => { if (n.alive) n.kvX = winner; });
          log(
            'drop',
            'LOST UPDATE!',
            isRu
              ? `Аномалия AP: конфликтующие значения [${distinct.join(' vs ')}] схлопнулись в x=${winner} — одна из подтверждённых клиенту транзакций потеряна!`
              : `AP Anomaly: conflicting values [${distinct.join(' vs ')}] collapsed to x=${winner} — a committed client write was silently lost!`
          );
          updateLivePanels();
        });
      } else {
        const best = nodes.reduce((a, b) => (b.kvVersion > a.kvVersion ? b : a));
        emitPacket(best.idx, 0, `sync x=${best.kvX}`, '#146a5d', () => {
          nodes.forEach((n) => {
            if (n.alive) {
              n.kvX = best.kvX;
              n.kvVersion = best.kvVersion;
            }
          });
          log('ok', 'SYNCED', isRu ? `Кворумное состояние x=${best.kvX} синхронизировано без потерь.` : `Quorum state x=${best.kvX} synced with zero anomalies.`);
          updateLivePanels();
        });
      }
    }
    updateLivePanels();
  }

  function computeInvariantStatus(): { ok: boolean; label: string } {
    const alive = nodes.filter((n) => n.alive);
    if (currentLessonId === 'echo') {
      return { ok: nodes[0].alive, label: nodes[0].alive ? 'RPC READY' : 'n0 OFFLINE' };
    }
    if (currentLessonId === 'unique-ids') {
      const all = nodes.flatMap((n) => n.ids);
      const unique = new Set(all).size === all.length;
      return { ok: unique, label: unique ? `100% UNIQUE (${all.length})` : 'COLLISION!' };
    }
    if (currentLessonId === 'broadcast') {
      const all = new Set(alive.flatMap((n) => n.broadcastSet));
      const synced = alive.every((n) => n.broadcastSet.length === all.size);
      return {
        ok: synced,
        label: synced
          ? isRu ? `СХОДИМОСТЬ OK (${all.size})` : `CONVERGED (${all.size})`
          : isRu ? 'РАСХОЖДЕНИЕ СЕГМЕНТОВ' : 'DIVERGED ISLANDS',
      };
    }
    if (currentLessonId === 'g-counter') {
      const sums = new Set(alive.map((n) => n.gCounter.reduce((a, b) => a + b, 0)));
      const synced = sums.size <= 1;
      const val = alive[0]?.gCounter.reduce((a, b) => a + b, 0) ?? 0;
      return {
        ok: synced,
        label: synced
          ? isRu ? `CRDT СХОДИМОСТЬ = ${val}` : `CRDT CONVERGED = ${val}`
          : isRu ? 'РАЗНЫЕ ЛОКАЛЬНЫЕ СУММЫ' : 'PARTITIONED SUMS',
      };
    }
    if (currentLessonId === 'replicated-log') {
      const hasQuorum = alive.length >= 3;
      return {
        ok: hasQuorum,
        label: hasQuorum
          ? isRu ? `КВОРУМ PAXOS OK (${nextLogSeq})` : `PAXOS QUORUM OK (${nextLogSeq})`
          : isRu ? 'НЕТ КВОРУМА (<3/5)' : 'QUORUM LOST (<3/5)',
      };
    }
    // transactions
    if (anomalyDetected) {
      return {
        ok: false,
        label: isRu ? 'АНОМАЛИЯ AP: LOST UPDATE' : 'AP ANOMALY: LOST UPDATE',
      };
    }
    return {
      ok: true,
      label: strictMode
        ? isRu ? 'STRICT SERIALIZABLE OK' : 'STRICT SERIALIZABLE OK'
        : isRu ? 'TOTAL AVAILABILITY (AP)' : 'TOTAL AVAILABILITY (AP)',
    };
  }

  function nodeSummaryText(n: SimNode): string {
    if (!n.alive) return 'OFFLINE';
    switch (currentLessonId) {
      case 'echo':
        return `replies: ${n.echoCount}`;
      case 'unique-ids':
        return n.ids.length ? `last: ${n.ids[n.ids.length - 1]}` : 'idle';
      case 'broadcast':
        return `[${n.broadcastSet.join(', ')}]`;
      case 'g-counter':
        return `sum=${n.gCounter.reduce((a, b) => a + b, 0)} · [${n.gCounter.join(',')}]`;
      case 'replicated-log':
        return n.replicatedLog.length
          ? `len=${n.replicatedLog.length} · tail #${n.replicatedLog[n.replicatedLog.length - 1].offset}`
          : 'log: empty';
      case 'transactions':
        return `x = ${n.kvX} (v${n.kvVersion})`;
    }
  }

  function renderSvgLayer(): string {
    const edgeLines = EDGES.map(([a, b]) => {
      const na = nodes[a];
      const nb = nodes[b];
      const broken = partitioned && na.side !== nb.side;
      return `<line x1="${na.x}" y1="${na.y}" x2="${nb.x}" y2="${nb.y}" class="sim-edge ${broken ? 'is-broken' : ''}" />`;
    }).join('');

    const faultLine = partitioned
      ? `<g class="sim-fault-group">
          <line x1="252" y1="24" x2="252" y2="386" class="sim-fault-line" />
          <rect x="190" y="10" width="124" height="22" rx="4" fill="#cf4520" />
          <text x="252" y="25" text-anchor="middle" fill="#fffaf4" font-family="var(--relega-font-mono)" font-size="10.5" font-weight="700">NETWORK PARTITION</text>
        </g>`
      : '';

    const packetEls = packets
      .map((p) => {
        const na = nodes[p.from];
        const nb = nodes[p.to];
        const maxT = p.dropped ? 0.5 : 1;
        const t = Math.min(p.progress, maxT);
        const cx = na.x + (nb.x - na.x) * t;
        const cy = na.y + (nb.y - na.y) * t;
        const op = p.dropped && p.progress > 0.52 ? Math.max(0, 1 - (p.progress - 0.52) * 3.5) : 1;
        return `<g transform="translate(${cx.toFixed(1)} ${cy.toFixed(1)})" opacity="${op.toFixed(2)}" pointer-events="none">
          <circle r="6" fill="${p.color}" stroke="#efece0" stroke-width="1.5"/>
          <rect x="-36" y="-24" width="72" height="16" rx="3" fill="#181a20" stroke="${p.color}" stroke-width="1"/>
          <text x="0" y="-12.5" text-anchor="middle" fill="#efece0" font-family="var(--relega-font-mono)" font-size="9" font-weight="700">${escapeHtml(p.dropped && p.progress > 0.48 ? '✕ DROP' : p.label)}</text>
        </g>`;
      })
      .join('');

    const nodeEls = nodes
      .map((n) => {
        const badge = nodeSummaryText(n);
        const shortBadge = badge.length > 16 ? badge.slice(0, 15) + '…' : badge;
        return `<g class="sim-node ${n.alive ? 'is-alive' : 'is-dead'}" data-toggle-node="${n.idx}" transform="translate(${n.x} ${n.y})" role="button" tabindex="0" aria-label="${n.id} ${n.alive ? 'online' : 'offline'}">
          <circle r="31" class="sim-node-ring"/>
          <circle r="24" class="sim-node-core"/>
          <text y="-2" text-anchor="middle" class="sim-node-id">${n.id}</text>
          <text y="12" text-anchor="middle" class="sim-node-side">${n.alive ? (n.side === 'left' ? 'L' : 'R') : 'DOWN'}</text>
          <rect x="-54" y="34" width="108" height="20" rx="4" class="sim-node-pill"/>
          <text y="47.5" text-anchor="middle" class="sim-node-val">${escapeHtml(shortBadge)}</text>
        </g>`;
      })
      .join('');

    return `<svg viewBox="0 0 600 412" class="sim-svg" aria-label="${ui.simHeading}">
      ${edgeLines}
      ${faultLine}
      ${nodeEls}
      ${packetEls}
    </svg>`;
  }

  function redrawNetwork() {
    const slot = document.getElementById('sim-canvas-slot');
    if (!slot) return;
    const focused = slot.querySelector<SVGElement>('[data-toggle-node]:focus')?.dataset.toggleNode;
    slot.innerHTML = renderSvgLayer();
    if (focused !== undefined) {
      slot.querySelector<SVGElement>(`[data-toggle-node="${focused}"]`)?.focus({ preventScroll: true });
    }
  }

  function ensureLoop() {
    if (rafId) return;
    const tick = () => {
      let dirty = false;
      const keep: Packet[] = [];
      for (const p of packets) {
        p.progress += 0.026;
        dirty = true;
        if (p.progress >= 1) {
          if (!p.dropped && p.onArrive) p.onArrive();
        } else if (p.dropped && p.progress >= 0.85) {
          // finished drop fade
        } else {
          keep.push(p);
        }
      }
      packets = keep;
      if (dirty) redrawNetwork();
      if (packets.length > 0) {
        rafId = requestAnimationFrame(tick);
      } else {
        rafId = 0;
      }
    };
    rafId = requestAnimationFrame(tick);
  }

  function updateLivePanels() {
    redrawNetwork();

    const aliveCount = nodes.filter((n) => n.alive).length;
    const inv = computeInvariantStatus();

    const statEl = document.getElementById('sim-stats-slot');
    if (statEl) {
      statEl.innerHTML = `
        <div class="sim-stat"><span>${ui.statNodes}</span><strong>${aliveCount} / 5</strong></div>
        <div class="sim-stat"><span>${ui.statMsgs}</span><strong>${msgCount}</strong></div>
        <div class="sim-stat"><span>${ui.statPartition}</span><strong class="${partitioned ? 'is-warn' : ''}">${partitioned ? ui.partitionOn : ui.partitionOff}</strong></div>
        <div class="sim-stat"><span>${ui.statInvariant}</span><strong class="${inv.ok ? 'is-ok' : 'is-err'}">${inv.label}</strong></div>
      `;
    }

    const partBtn = document.getElementById('sim-partition-btn');
    if (partBtn) {
      partBtn.textContent = partitioned ? ui.healBtn : ui.splitBtn;
      partBtn.classList.toggle('is-partitioned', partitioned);
    }

    const nodeTable = document.getElementById('sim-nodes-slot');
    if (nodeTable) {
      nodeTable.innerHTML = nodes
        .map(
          (n) => `<div class="sim-node-row ${n.alive ? '' : 'is-dead'}">
            <span class="sim-node-tag">${n.id}</span>
            <span class="sim-node-state">${escapeHtml(nodeSummaryText(n))}</span>
          </div>`
        )
        .join('');
    }

    const logSlot = document.getElementById('sim-wire-slot');
    if (logSlot) {
      logSlot.innerHTML = wireLog
        .map(
          (e) => `<div class="wire-row"><span class="wire-tag wire-tag--${e.kind}">${e.tag}</span><span>${escapeHtml(e.msg)}</span></div>`
        )
        .join('');
    }
  }

  function renderFull() {
    syncLocaleHashLinks();
    const lesson = activeLesson();
    const idx = lessons.findIndex((l) => l.id === lesson.id);
    const prev = idx > 0 ? lessons[idx - 1] : null;
    const next = idx < lessons.length - 1 ? lessons[idx + 1] : null;
    const completedSet = new Set(readCourseProgress().distributed.completed);
    const isDone = completedSet.has(lesson.id);
    const doneLabel = isRu
      ? isDone
        ? 'Урок пройден (снять)'
        : 'Отметить урок пройденным'
      : isDone
        ? 'Lesson completed (undo)'
        : 'Mark lesson completed';
    const backToHubLabel = isRu ? '← Все курсы' : '← All courses';
    const nextCourseLabel = isRu ? 'Курс 03: TUI-администрирование →' : 'Course 03: TUI Operations →';

    root!.innerHTML = `
      <section class="course-hero">
        <div class="course-hero-inner">
          <div>
            <h1>${bundle.heroTitle}</h1>
            <p class="course-lead">${formatCourseText(bundle.heroLead, locale)}</p>
            <div class="course-hero-links">
              <a class="btn-limestone" href="${hubUrl}">${backToHubLabel}</a>
              <a class="btn-limestone" href="${archBase}">${ui.openArch}</a>
              <a class="btn-limestone" href="${clusterDocs}">${ui.openDocs}</a>
            </div>
          </div>
          <figure class="course-hero-plate">
            <img src="${withBase('/assets/plates/section-paxos-quorum.png')}" alt="${bundle.heroCaption}" />
            <figcaption>${bundle.heroCaption}</figcaption>
          </figure>
        </div>
      </section>

      <div class="course-shell">
        <aside class="course-sidebar" aria-label="${ui.lessonsHeading}">
          <div class="course-sidebar-title">${ui.lessonsHeading} (${completedSet.size}/${lessons.length})</div>
          <nav class="course-lesson-nav">
            ${lessons
              .map(
                (l) => `<a href="#${l.id}" class="course-lesson-link ${l.id === lesson.id ? 'is-active' : ''} ${completedSet.has(l.id) ? 'is-done' : ''}" data-select-lesson="${l.id}">
                  <span class="lesson-num">${completedSet.has(l.id) ? '✓' : l.num}</span>
                  <span class="lesson-info"><strong>${l.shortTitle}</strong><small>${l.capBadge}</small></span>
                </a>`
              )
              .join('')}
          </nav>
        </aside>

        <div class="course-main">
          <div class="lesson-header">
            <h2>${lesson.num} · ${lesson.title}</h2>
            <p class="lesson-tagline">
              ${formatCourseText(lesson.tagline, locale)}
              <span class="lesson-cap-pill" style="margin-inline-start:0.45rem;vertical-align:middle">${lesson.capBadge}</span>
            </p>
          </div>

          <!-- Interactive Cluster Network Simulator -->
          <section class="sim-deck">
            <div class="sim-deck-bar">
              <div class="sim-controls-left">
                <button type="button" class="btn-primary" data-sim-act="primary">${lesson.primaryAction}</button>
                ${
                  lesson.secondaryAction
                    ? `<button type="button" class="btn-secondary" data-sim-act="secondary">${lesson.secondaryAction}</button>`
                    : ''
                }
                ${
                  lesson.id === 'transactions'
                    ? `<button type="button" class="btn-secondary" data-sim-act="toggle-cap">${strictMode ? ui.modeStrict : ui.modeAvail}</button>`
                    : ''
                }
              </div>
              <div class="sim-controls-right">
                <button type="button" id="sim-partition-btn" class="btn-knife ${partitioned ? 'is-partitioned' : ''}" data-sim-act="partition">${partitioned ? ui.healBtn : ui.splitBtn}</button>
                <button type="button" class="btn-secondary" data-sim-act="reset">${ui.resetBtn}</button>
              </div>
            </div>

            <div id="sim-stats-slot" class="sim-stats-strip"></div>

            <div class="sim-stage-grid">
              <div class="sim-canvas-wrap">
                <div id="sim-canvas-slot"></div>
                <div class="sim-canvas-hint">${ui.nodeClickHint}</div>
              </div>

              <div class="sim-inspectors">
                <div class="sim-box">
                  <div class="sim-box-head">${ui.nodeStateLabel}</div>
                  <div id="sim-nodes-slot" class="sim-nodes-list"></div>
                </div>
                <div class="sim-box">
                  <div class="sim-box-head">${ui.wireLogLabel}</div>
                  <div id="sim-wire-slot" class="sim-wire-list"></div>
                </div>
              </div>
            </div>
          </section>

          <!-- Guided "Try to Break It" Lab Callout -->
          <div class="lab-callout">
            <span class="lab-callout-label">${ui.experimentLabel}</span>
            <p>${formatCourseText(lesson.experiment, locale)}</p>
          </div>

          <!-- Theory + Protocol + Relega Rust Implementation -->
          <div class="lesson-theory">
            ${lesson.theory.map((p) => `<p>${formatCourseText(p, locale)}</p>`).join('')}
          </div>

          <div class="lesson-code-grid">
            <div class="lesson-code-card relega-dark-shiki">
              <div class="lesson-code-head">
                <span>${ui.protocolLabel}</span>
                <span>JSON</span>
              </div>
              ${highlightedCode[lesson.id]?.protocol ?? `<pre><code>${escapeHtml(lesson.protocolJson)}</code></pre>`}
            </div>
            <div class="lesson-code-card relega-dark-shiki">
              <div class="lesson-code-head">
                <span>${ui.relegaLabel}</span>
                <span>${lesson.relegaCodeTitle}</span>
              </div>
              ${highlightedCode[lesson.id]?.relega ?? `<pre><code>${escapeHtml(lesson.relegaCode)}</code></pre>`}
            </div>
          </div>

          <div class="lesson-pager">
            ${prev ? `<a class="btn-limestone" href="#${prev.id}" data-select-lesson="${prev.id}">← ${prev.num} · ${prev.shortTitle}</a>` : `<a class="btn-limestone" href="${hubUrl}">${backToHubLabel}</a>`}
            <button type="button" class="btn-secondary lesson-complete-btn ${isDone ? 'is-done' : ''}" data-toggle-done="${lesson.id}">${doneLabel}</button>
            ${next ? `<a class="btn-primary" href="#${next.id}" data-select-lesson="${next.id}">${next.num} · ${next.shortTitle} →</a>` : `<a class="btn-primary" href="${observerUrl}">${nextCourseLabel}</a>`}
          </div>
        </div>
      </div>
    `;

    updateLivePanels();
  }

  function syncFromHash() {
    const raw = location.hash.replace('#', '') as LessonId;
    if (lessons.some((l) => l.id === raw)) {
      currentLessonId = raw;
    } else {
      currentLessonId = 'echo';
    }
    resetSim(true);
    renderFull();
  }

  function toggleNode(el: SVGElement) {
    const n = nodes[Number(el.dataset.toggleNode)];
    if (!n) return;
    n.alive = !n.alive;
    log(
      n.alive ? 'ok' : 'drop',
      n.alive ? 'REBOOT' : 'CRASH',
      isRu
        ? `Узел ${n.id} ${n.alive ? 'перезапущен и вернулся в сеть' : 'упал (SIGKILL)'}`
        : `Node ${n.id} ${n.alive ? 'rebooted and rejoined mesh' : 'crashed (SIGKILL)'}`
    );
    updateLivePanels();
  }

  root.addEventListener('keydown', (e) => {
    if (e.key !== 'Enter' && e.key !== ' ') return;
    if (!(e.target instanceof SVGElement) || !e.target.matches('[data-toggle-node]')) return;
    e.preventDefault();
    if (!e.repeat) toggleNode(e.target);
  });

  root.addEventListener('click', (e) => {
    if (!(e.target instanceof Element)) return;

    const lessonLink = e.target.closest<HTMLElement>('[data-select-lesson]');
    if (lessonLink) {
      e.preventDefault();
      const target = lessonLink.dataset.selectLesson as LessonId;
      if (target && target !== currentLessonId) {
        currentLessonId = target;
        history.replaceState(null, '', `#${target}`);
        resetSim(true);
        renderFull();
        window.scrollTo({ top: 320, behavior: 'smooth' });
      }
      return;
    }

    const nodeEl = e.target.closest<SVGElement>('[data-toggle-node]');
    if (nodeEl) {
      toggleNode(nodeEl);
      return;
    }

    const doneBtn = e.target.closest<HTMLElement>('[data-toggle-done]');
    if (doneBtn) {
      const targetId = doneBtn.dataset.toggleDone;
      if (targetId) {
        toggleDistributedLessonComplete(targetId);
        renderFull();
      }
      return;
    }

    const actBtn = e.target.closest<HTMLElement>('[data-sim-act]');
    if (!actBtn) return;
    const act = actBtn.dataset.simAct;
    if (act === 'primary') {
      handlePrimaryAction();
      toggleDistributedLessonComplete(currentLessonId, true);
    } else if (act === 'secondary') {
      handleSecondaryAction();
      toggleDistributedLessonComplete(currentLessonId, true);
    } else if (act === 'toggle-cap') {
      strictMode = !strictMode;
      resetSim(false);
      log(
        'info',
        strictMode ? 'MODE: CP' : 'MODE: AP',
        strictMode
          ? isRu
            ? 'Включён Strict Serializable (CP / Paxos): кворум 3/5 обязателен, 0 аномалий.'
            : 'Switched to Strict Serializable (CP / Paxos): 3/5 quorum required, zero anomalies.'
          : isRu
            ? 'Включён Total Availability (AP): оба сегмента принимают транзакции, возможны конфликты.'
            : 'Switched to Total Availability (AP): both halves accept writes, conflicts possible.'
      );
      renderFull();
    } else if (act === 'partition') {
      if (partitioned) {
        healAndSync();
      } else {
        partitioned = true;
        log(
          'drop',
          'PARTITION',
          isRu
            ? 'Сеть разорвана: левый сегмент {n0, n1} отрезан от правого {n2, n3, n4}!'
            : 'Network partitioned: left island {n0, n1} isolated from right {n2, n3, n4}!'
        );
        updateLivePanels();
      }
    } else if (act === 'reset') {
      resetSim(true);
      updateLivePanels();
    }
  });

  window.addEventListener('hashchange', syncFromHash);
  syncFromHash();
}
