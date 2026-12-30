import { formatCourseText } from '../course-rich-text';
import { escapeHtml } from '../rich-text';
import type { Locale } from '../site';

type OverflowPolicy = 'reject' | 'drop_oldest' | 'coalesce';
type Lane = 'control' | 'high' | 'normal';

interface QueuedTurn {
  id: number;
  lane: Lane;
  label: string;
  count: number;
}

interface MailboxState {
  policy: OverflowPolicy;
  capacity: number;
  budgetLimit: number;
  otherInFlight: number;
  nextId: number;
  control: QueuedTurn[];
  high: QueuedTurn[];
  normal: QueuedTurn[];
  inFlight: QueuedTurn | null;
  handled: number;
  rejectedFull: number;
  rejectedCap: number;
  dropped: number;
  coalesced: number;
  peerCount: number;
  peerInbox: string[];
  log: Array<{ tone: 'ok' | 'warn' | 'err' | 'info'; text: string }>;
}

export function mountMailboxLab(container: HTMLElement, locale: Locale): void {
  const isRu = locale === 'ru';

  const makeInitial = (policy: OverflowPolicy = 'reject'): MailboxState => ({
    policy,
    capacity: 4,
    budgetLimit: 3,
    otherInFlight: 1,
    nextId: 1,
    control: [],
    high: [],
    normal: [],
    inFlight: null,
    handled: 0,
    rejectedFull: 0,
    rejectedCap: 0,
    dropped: 0,
    coalesced: 0,
    peerCount: 0,
    peerInbox: [],
    log: [
      {
        tone: 'info',
        text: isRu
          ? 'Актор готов. Отправляйте обычные/срочные ходы или запустите всплеск нагрузки, чтобы проверить backpressure.'
          : 'Actor ready. Enqueue Normal/High turns or fire a burst to observe bounded mailbox backpressure.',
      },
    ],
  });

  let state = makeInitial('reject');

  function pushLog(tone: 'ok' | 'warn' | 'err' | 'info', text: string) {
    state.log.unshift({ tone, text });
    if (state.log.length > 8) state.log.pop();
  }

  function turnQueueLen(): number {
    return state.high.length + state.normal.length;
  }

  function inFlightTotal(): number {
    return state.otherInFlight + (state.inFlight ? 1 : 0);
  }

  function enqueueTurn(lane: 'high' | 'normal', kind: 'cmd' | 'forward') {
    if (inFlightTotal() >= state.budgetLimit && state.inFlight !== null && turnQueueLen() >= state.capacity) {
      // Fall through to normal budget/mailbox checks below.
    }
    const id = state.nextId++;
    const label = kind === 'forward' ? `fwd#${id}` : `msg#${id}`;

    if (inFlightTotal() >= state.budgetLimit) {
      state.rejectedCap += 1;
      pushLog(
        'err',
        isRu
          ? `\`RejectReason::Capacity\` (\`${label}\`): глобальный \`InFlightBudget\` ${inFlightTotal()}/${state.budgetLimit} исчерпан.`
          : `\`RejectReason::Capacity\` (\`${label}\`): global \`InFlightBudget\` ${inFlightTotal()}/${state.budgetLimit} exhausted.`,
      );
      render();
      return;
    }

    if (turnQueueLen() >= state.capacity) {
      if (state.policy === 'reject') {
        state.rejectedFull += 1;
        pushLog(
          'err',
          isRu
            ? `\`RejectReason::Full\` (\`${label}\`): почтовый ящик ${turnQueueLen()}/${state.capacity} заполнен.`
            : `\`RejectReason::Full\` (\`${label}\`): mailbox ${turnQueueLen()}/${state.capacity} is full.`,
        );
        render();
        return;
      }

      if (state.policy === 'drop_oldest') {
        const victim = state.normal.shift() ?? state.high.shift();
        if (victim) {
          state.dropped += 1;
          pushLog(
            'warn',
            isRu
              ? `\`DropOldest\`: вытеснен \`${victim.label}\` (из полосы ${victim.lane.toUpperCase()}) ради \`${label}\`.`
              : `\`DropOldest\`: evicted \`${victim.label}\` (from ${victim.lane.toUpperCase()} lane) to admit \`${label}\`.`,
          );
        }
      } else if (state.policy === 'coalesce') {
        const targetLane = lane === 'high' ? state.high : state.normal;
        const tail = targetLane[targetLane.length - 1];
        if (tail) {
          tail.count += 1;
          tail.label = `${tail.label.split('×')[0]}×${tail.count}`;
          state.coalesced += 1;
          pushLog(
            'warn',
            isRu
              ? `\`Coalesce\`: \`${label}\` объединён с хвостом полосы ${lane.toUpperCase()} (\`${tail.label}\`).`
              : `\`Coalesce\`: merged \`${label}\` into ${lane.toUpperCase()} tail (\`${tail.label}\`).`,
          );
          render();
          return;
        }
        state.rejectedFull += 1;
        pushLog(
          'err',
          isRu
            ? `\`RejectReason::Full\` (\`${label}\`): в полосе ${lane.toUpperCase()} нет хвоста для слияния.`
            : `\`RejectReason::Full\` (\`${label}\`): no tail item in ${lane.toUpperCase()} lane to coalesce.`,
        );
        render();
        return;
      }
    }

    const item: QueuedTurn = { id, lane, label, count: 1 };
    if (lane === 'high') {
      state.high.push(item);
    } else {
      state.normal.push(item);
    }
    pushLog(
      'info',
      isRu
        ? `В очередь ${lane.toUpperCase()} добавлен ${label} (глубина ${turnQueueLen()}/${state.capacity}).`
        : `Enqueued ${label} into ${lane.toUpperCase()} lane (depth ${turnQueueLen()}/${state.capacity}).`,
    );
    render();
  }

  function enqueueControl() {
    const id = state.nextId++;
    const item: QueuedTurn = { id, lane: 'control', label: `ctrl#${id}`, count: 1 };
    state.control.push(item);
    pushLog(
      'warn',
      isRu
        ? `Внеполосный сигнал ${item.label} принят в Control Lane (не блокируется полной очередью ходов).`
        : `Out-of-band ${item.label} accepted into Control Lane (never blocked by full turn queue).`,
    );
    render();
  }

  function step() {
    if (state.inFlight) {
      const finished = state.inFlight;
      state.inFlight = null;
      state.handled += 1;
      if (finished.label.startsWith('fwd#')) {
        state.peerInbox.push(`ping(${finished.label})`);
        pushLog(
          'ok',
          isRu
            ? `Завершён ${finished.label}: отправлено асинхронное письмо в Actor B (без общей памяти).`
            : `Finished ${finished.label}: forwarded async message to Actor B (zero shared state).`,
        );
      } else {
        pushLog(
          'ok',
          isRu
            ? `Завершён ${finished.label} из полосы ${finished.lane.toUpperCase()}.`
            : `Finished ${finished.label} from ${finished.lane.toUpperCase()} lane.`,
        );
      }
    } else {
      const next = state.control.shift() ?? state.high.shift() ?? state.normal.shift() ?? null;
      if (next) {
        state.inFlight = next;
        pushLog(
          'info',
          isRu
            ? `Взят в работу ${next.label} (приоритет: Control -> High -> Normal).`
            : `Dispatched ${next.label} (strict order: Control -> High -> Normal).`,
        );
      } else if (state.peerInbox.length > 0) {
        const peerMsg = state.peerInbox.shift()!;
        state.peerCount += 1;
        pushLog(
          'ok',
          isRu
            ? `Actor B обработал ${peerMsg} (счётчик B = ${state.peerCount}).`
            : `Actor B processed ${peerMsg} (B count = ${state.peerCount}).`,
        );
      } else {
        pushLog(
          'info',
          isRu ? 'Очереди пусты, актор простаивает (0 Tokio-задач).' : 'Queues empty, actor idle (0 Tokio tasks held).',
        );
      }
    }
    render();
  }

  function burst() {
    for (let i = 0; i < 5; i++) {
      enqueueTurn(i === 3 ? 'high' : 'normal', 'cmd');
    }
  }

  function nextSource(): Lane | 'finish' | 'peer' | 'idle' {
    if (state.inFlight) return 'finish';
    if (state.control.length > 0) return 'control';
    if (state.high.length > 0) return 'high';
    if (state.normal.length > 0) return 'normal';
    if (state.peerInbox.length > 0) return 'peer';
    return 'idle';
  }

  function render() {
    const next = nextSource();
    const policies: Array<{ id: OverflowPolicy; label: string }> = [
      { id: 'reject', label: 'OverflowPolicy::Reject' },
      { id: 'drop_oldest', label: 'OverflowPolicy::DropOldest' },
      { id: 'coalesce', label: 'OverflowPolicy::Coalesce' },
    ];

    const renderLane = (lane: Lane, title: string, items: QueuedTurn[], note: string) => `
      <div class="lab-lane ${next === lane ? 'is-next' : ''}">
        <div class="lab-lane-head">
          <strong>${title}</strong>
          <span>${note}</span>
        </div>
        <div class="lab-pills">
          ${
            items.length === 0
              ? `<span class="lab-empty">${isRu ? 'пусто' : 'empty'}</span>`
              : items
                  .map(
                    (item, idx) =>
                      `<span class="lab-pill lab-pill--${lane} ${idx === 0 && next === lane ? 'is-head' : ''}">${escapeHtml(item.label)}</span>`,
                  )
                  .join('')
          }
        </div>
      </div>
    `;

    container.innerHTML = `
      <div class="lab-shell">
        <div class="lab-toolbar">
          <div class="lab-seg" role="group" aria-label="OverflowPolicy">
            ${policies
              .map(
                (p) =>
                  `<button type="button" class="lab-seg-btn ${state.policy === p.id ? 'is-active' : ''}" data-policy="${p.id}">${p.label}</button>`,
              )
              .join('')}
          </div>
          <div class="lab-actions">
            <button type="button" class="btn-primary lab-btn" data-act="step">${isRu ? 'Шаг (Step)' : 'Step'}</button>
            <button type="button" class="btn-secondary lab-btn" data-act="reset">${isRu ? 'Сброс' : 'Reset'}</button>
          </div>
        </div>

        <div class="lab-controls-row">
          <button type="button" class="btn-limestone lab-btn" data-act="normal">${isRu ? '+ Normal ход' : '+ Normal turn'}</button>
          <button type="button" class="btn-limestone lab-btn" data-act="high">${isRu ? '+ High ход' : '+ High turn'}</button>
          <button type="button" class="btn-limestone lab-btn" data-act="forward">${isRu ? '+ Forward -> Actor B' : '+ Forward -> Actor B'}</button>
          <button type="button" class="btn-limestone lab-btn" data-act="control">${isRu ? '+ Control сигнал' : '+ Control signal'}</button>
          <button type="button" class="btn-limestone lab-btn" data-act="burst">${isRu ? 'Всплеск ×5' : 'Burst ×5'}</button>
          <button type="button" class="btn-limestone lab-btn" data-act="toggle-budget">
            ${isRu ? `Другие акторы in-flight: ${state.otherInFlight}/${state.budgetLimit}` : `Other in-flight: ${state.otherInFlight}/${state.budgetLimit}`}
          </button>
        </div>

        <div class="lab-grid-2">
          <div class="lab-panel">
            <div class="lab-panel-head">
              <strong>Actor A · Mailbox (${turnQueueLen()}/${state.capacity})</strong>
              <span>${formatCourseText(`\`InFlightBudget\`: ${inFlightTotal()}/${state.budgetLimit}`, locale)}</span>
            </div>
            ${renderLane('control', '1. Control Lane', state.control, isRu ? 'админ/evict/таймеры (не блокируется)' : 'admin/evict/timers (out-of-band)')}
            ${renderLane('high', formatCourseText('2. `Priority::High`', locale), state.high, isRu ? 'обгоняет Normal' : 'preempts Normal')}
            ${renderLane('normal', formatCourseText('3. `Priority::Normal`', locale), state.normal, isRu ? 'основная FIFO-очередь' : 'standard FIFO queue')}
          </div>

          <div class="lab-panel">
            <div class="lab-panel-head">
              <strong>${isRu ? 'Исполнитель и Actor B' : 'Worker Execution & Actor B'}</strong>
              <span>${state.inFlight ? 'BUSY' : 'IDLE'}</span>
            </div>

            <div class="lab-exec-box ${next === 'finish' ? 'is-next' : ''}">
              <div class="lab-exec-title">${isRu ? 'Активный ход Actor A' : 'Actor A in-flight turn'}</div>
              <div class="lab-exec-val">
                ${
                  state.inFlight
                    ? `<code>${escapeHtml(state.inFlight.label)}</code> · ${isRu ? 'нажмите Step для завершения' : 'press Step to finish'}`
                    : isRu
                      ? 'свободен (0 Tokio-задач в простое)'
                      : 'idle (0 Tokio tasks while idle)'
                }
              </div>
            </div>

            <div class="lab-exec-box ${next === 'peer' ? 'is-next' : ''}">
              <div class="lab-exec-title">Actor B (${isRu ? 'счётчик' : 'count'} = ${state.peerCount})</div>
              <div class="lab-pills">
                ${
                  state.peerInbox.length === 0
                    ? `<span class="lab-empty">${isRu ? 'входящих писем нет' : 'no incoming messages'}</span>`
                    : state.peerInbox.map((m) => `<span class="lab-pill lab-pill--high">${escapeHtml(m)}</span>`).join('')
                }
              </div>
            </div>

            <div class="lab-metrics">
              <div><span>${isRu ? 'Обработано' : 'Handled'}</span><strong>${state.handled}</strong></div>
              <div><span>${formatCourseText('`RejectReason::Full`', locale)}</span><strong>${state.rejectedFull}</strong></div>
              <div><span>${formatCourseText('`RejectReason::Capacity`', locale)}</span><strong>${state.rejectedCap}</strong></div>
              <div><span>Drop / Merge</span><strong>${state.dropped} / ${state.coalesced}</strong></div>
            </div>
          </div>
        </div>

        <div class="lab-log">
          ${state.log
            .map(
              (entry) =>
                `<div class="lab-log-row lab-log-row--${entry.tone}">${formatCourseText(entry.text, locale)}</div>`,
            )
            .join('')}
        </div>
      </div>
    `;
  }

  container.addEventListener('click', (ev) => {
    const target = ev.target instanceof Element ? ev.target.closest<HTMLElement>('button') : null;
    if (!target) return;
    const pol = target.dataset.policy as OverflowPolicy | undefined;
    if (pol) {
      state.policy = pol;
      pushLog(
        'info',
        isRu ? `Выбрана политика переполнения: ${pol}.` : `Switched overflow policy to ${pol}.`,
      );
      render();
      return;
    }
    const act = target.dataset.act;
    if (act === 'step') step();
    else if (act === 'reset') {
      state = makeInitial(state.policy);
      render();
    } else if (act === 'normal') enqueueTurn('normal', 'cmd');
    else if (act === 'high') enqueueTurn('high', 'cmd');
    else if (act === 'forward') enqueueTurn('normal', 'forward');
    else if (act === 'control') enqueueControl();
    else if (act === 'burst') burst();
    else if (act === 'toggle-budget') {
      state.otherInFlight = (state.otherInFlight + 1) % (state.budgetLimit + 1);
      pushLog(
        'info',
        isRu
          ? `Фоновая нагрузка других акторов: ${state.otherInFlight}/${state.budgetLimit}.`
          : `Background in-flight load set to ${state.otherInFlight}/${state.budgetLimit}.`,
      );
      render();
    }
  });

  render();
}
