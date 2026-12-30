import { formatCourseText } from '../course-rich-text';
import { escapeHtml } from '../rich-text';
import type { Locale } from '../site';

type PanicPolicy = 'keep_state' | 'reload_from_loader' | 'quarantine_immediately';

interface QuarantineState {
  policy: PanicPolicy;
  nowSec: number;
  windowSec: number;
  maxRestarts: number;
  committedRevision: number;
  stateValue: string;
  loaderValue: string;
  crashTimestamps: number[];
  quarantinedUntilSec: number | null;
  domainErrors: number;
  panics: number;
  rejectedLimit: number;
  log: Array<{ tone: 'ok' | 'warn' | 'err' | 'info'; text: string }>;
}

export function mountQuarantineLab(container: HTMLElement, locale: Locale): void {
  const isRu = locale === 'ru';

  const makeInitial = (policy: PanicPolicy = 'keep_state'): QuarantineState => ({
    policy,
    nowSec: 0,
    windowSec: 60,
    maxRestarts: 3,
    committedRevision: 1,
    stateValue: 'balance=100, stage=Active',
    loaderValue: 'balance=100, stage=LoadedFromDB',
    crashTimestamps: [],
    quarantinedUntilSec: null,
    domainErrors: 0,
    panics: 0,
    rejectedLimit: 0,
    log: [
      {
        tone: 'info',
        text: isRu
          ? 'Виртуальный актор `order-042` активен. Сравните доменную ошибку `Result::Err` и панику `CatchUnwind`.'
          : 'Virtual actor `order-042` is active. Compare expected domain `Result::Err` against unexpected `CatchUnwind` panics.',
      },
    ],
  });

  let state = makeInitial('keep_state');

  function pushLog(tone: 'ok' | 'warn' | 'err' | 'info', text: string) {
    state.log.unshift({ tone, text });
    if (state.log.length > 8) state.log.pop();
  }

  function pruneWindow() {
    const cutoff = state.nowSec - state.windowSec;
    state.crashTimestamps = state.crashTimestamps.filter((ts) => ts > cutoff);
    if (state.quarantinedUntilSec !== null && state.nowSec >= state.quarantinedUntilSec) {
      state.quarantinedUntilSec = null;
      state.crashTimestamps = [];
      pushLog(
        'ok',
        isRu
          ? `t=${state.nowSec}s: окно карантина истекло, ключ order-042 снова принимает сообщения.`
          : `t=${state.nowSec}s: quarantine window expired; key order-042 accepts admissions again.`,
      );
    }
  }

  function isQuarantined(): boolean {
    return state.quarantinedUntilSec !== null && state.nowSec < state.quarantinedUntilSec;
  }

  function sendOk() {
    pruneWindow();
    if (isQuarantined()) {
      state.rejectedLimit += 1;
      pushLog(
        'err',
        isRu
          ? `\`RejectReason::RestartLimit\`: ключ в карантине ещё ${state.quarantinedUntilSec! - state.nowSec} с.`
          : `\`RejectReason::RestartLimit\`: key quarantined for ${(state.quarantinedUntilSec! - state.nowSec)}s more.`,
      );
      render();
      return;
    }
    state.committedRevision += 1;
    state.stateValue = `balance=${100 + state.committedRevision * 10}, stage=Active`;
    pushLog(
      'ok',
      isRu
        ? `t=${state.nowSec}s: \`Change::Set\` зафиксирован (rev ${state.committedRevision}).`
        : `t=${state.nowSec}s: \`Change::Set\` committed (rev ${state.committedRevision}).`,
    );
    render();
  }

  function sendDomainErr() {
    pruneWindow();
    if (isQuarantined()) {
      state.rejectedLimit += 1;
      pushLog(
        'err',
        isRu
          ? '`RejectReason::RestartLimit`: сначала снимите карантин или дождитесь окончания окна.'
          : '`RejectReason::RestartLimit`: unquarantine or wait for the window to expire first.',
      );
      render();
      return;
    }
    state.domainErrors += 1;
    pushLog(
      'warn',
      isRu
        ? `t=${state.nowSec}s: доменная ошибка \`Err(InsufficientFunds)\`. Состояние не изменилось, \`RestartBudget\` НЕ расходуется.`
        : `t=${state.nowSec}s: domain \`Err(InsufficientFunds)\`. State unchanged; \`RestartBudget\` NOT consumed.`,
    );
    render();
  }

  function sendPanic() {
    pruneWindow();
    if (isQuarantined()) {
      state.rejectedLimit += 1;
      pushLog(
        'err',
        isRu
          ? '`RejectReason::RestartLimit`: паникующий ключ уже изолирован в карантине.'
          : '`RejectReason::RestartLimit`: crashing key is already isolated in quarantine.',
      );
      render();
      return;
    }
    state.panics += 1;
    state.crashTimestamps.push(state.nowSec);

    if (state.policy === 'quarantine_immediately') {
      state.quarantinedUntilSec = state.nowSec + state.windowSec;
      pushLog(
        'err',
        isRu
          ? `t=${state.nowSec}s: \`CatchUnwind\` поймал панику. \`PanicPolicy::QuarantineImmediately\` мгновенно перевёл ключ в карантин на ${state.windowSec} с.`
          : `t=${state.nowSec}s: \`CatchUnwind\` caught panic. \`PanicPolicy::QuarantineImmediately\` isolated the key for ${state.windowSec}s.`,
      );
      render();
      return;
    }

    if (state.crashTimestamps.length >= state.maxRestarts) {
      state.quarantinedUntilSec = state.nowSec + state.windowSec;
      pushLog(
        'err',
        isRu
          ? `t=${state.nowSec}s: \`RestartBudget\` исчерпан (${state.crashTimestamps.length}/${state.maxRestarts} за ${state.windowSec} с). Почтовый ящик закрыт, ключ в карантине!`
          : `t=${state.nowSec}s: \`RestartBudget\` exhausted (${state.crashTimestamps.length}/${state.maxRestarts} in ${state.windowSec}s). Mailbox closed, key quarantined!`,
      );
      render();
      return;
    }

    if (state.policy === 'reload_from_loader') {
      state.stateValue = state.loaderValue;
      pushLog(
        'warn',
        isRu
          ? `t=${state.nowSec}s: паника (${state.crashTimestamps.length}/${state.maxRestarts}). \`ReloadFromLoader\` перечитает состояние из \`Initialize\` перед следующим ходом.`
          : `t=${state.nowSec}s: panic (${state.crashTimestamps.length}/${state.maxRestarts}). \`ReloadFromLoader\` re-runs \`Initialize\` before next turn.`,
      );
    } else {
      pushLog(
        'warn',
        isRu
          ? `t=${state.nowSec}s: паника (${state.crashTimestamps.length}/${state.maxRestarts}). \`KeepState\` сохранил последний зафиксированный \`Arc<S>\` (rev ${state.committedRevision}).`
          : `t=${state.nowSec}s: panic (${state.crashTimestamps.length}/${state.maxRestarts}). \`KeepState\` preserved last committed \`Arc<S>\` (rev ${state.committedRevision}).`,
      );
    }
    render();
  }

  function advanceTime(deltaSec: number) {
    state.nowSec += deltaSec;
    pruneWindow();
    pushLog(
      'info',
      isRu
        ? `Виртуальные часы сдвинуты на +${deltaSec} с (сейчас t=${state.nowSec}s, падений в окне: ${state.crashTimestamps.length}/${state.maxRestarts}).`
        : `Virtual clock advanced +${deltaSec}s (now t=${state.nowSec}s, crashes in window: ${state.crashTimestamps.length}/${state.maxRestarts}).`,
    );
    render();
  }

  function unquarantine() {
    if (!isQuarantined()) {
      pushLog(
        'info',
        isRu ? 'Ключ не в карантине.' : 'Key is not currently quarantined.',
      );
    } else {
      state.quarantinedUntilSec = null;
      state.crashTimestamps = [];
      pushLog(
        'ok',
        isRu
          ? 'Оператор вызвал `Actors::admin_unquarantine("order-042")`: карантин и счётчик падений сброшены.'
          : 'Operator called `Actors::admin_unquarantine("order-042")`: quarantine and crash window cleared.',
      );
    }
    render();
  }

  function render() {
    const quar = isQuarantined();
    const remaining = quar ? state.quarantinedUntilSec! - state.nowSec : 0;
    const policies: Array<{ id: PanicPolicy; label: string }> = [
      { id: 'keep_state', label: 'KeepState' },
      { id: 'reload_from_loader', label: 'ReloadFromLoader' },
      { id: 'quarantine_immediately', label: 'QuarantineImmediately' },
    ];

    container.innerHTML = `
      <div class="lab-shell">
        <div class="lab-toolbar">
          <div class="lab-seg" role="group" aria-label="PanicPolicy">
            ${policies
              .map(
                (p) =>
                  `<button type="button" class="lab-seg-btn ${state.policy === p.id ? 'is-active' : ''}" data-policy="${p.id}">PanicPolicy::${p.label}</button>`,
              )
              .join('')}
          </div>
          <div class="lab-actions">
            <button type="button" class="btn-secondary lab-btn" data-act="reset">${isRu ? 'Сброс' : 'Reset'}</button>
          </div>
        </div>

        <div class="lab-controls-row">
          <button type="button" class="btn-primary lab-btn" data-act="ok">${isRu ? 'Нормальный ход (Ok)' : 'Valid turn (Ok)'}</button>
          <button type="button" class="btn-limestone lab-btn" data-act="err">${isRu ? 'Доменная ошибка (Err)' : 'Domain error (Err)'}</button>
          <button type="button" class="btn-limestone lab-btn lab-btn--danger" data-act="panic">${isRu ? 'Вызвать panic!' : 'Trigger panic!'}</button>
          <button type="button" class="btn-limestone lab-btn" data-act="tick25">+25s</button>
          <button type="button" class="btn-limestone lab-btn" data-act="unquarantine" ${quar ? '' : 'disabled'}>admin_unquarantine</button>
        </div>

        <div class="lab-grid-2">
          <div class="lab-panel">
            <div class="lab-panel-head">
              <strong>Key: order-042</strong>
              <span class="lab-status-badge ${quar ? 'is-err' : 'is-ok'}">
                ${quar ? `QUARANTINED (${remaining}s)` : 'ACTIVE'}
              </span>
            </div>

            <div class="lab-kv-list">
              <div><span>${formatCourseText('t (`ManualClock`)', locale)}</span><strong>${state.nowSec}s</strong></div>
              <div><span>Revision</span><strong>rev ${state.committedRevision}</strong></div>
              <div><span>Arc&lt;State&gt;</span><code>${escapeHtml(state.stateValue)}</code></div>
              <div><span>${formatCourseText('`RestartBudget`', locale)}</span><strong>${state.crashTimestamps.length} / ${state.maxRestarts} (${state.windowSec}s)</strong></div>
            </div>

            <div class="lab-budget-slots" aria-label="RestartBudget slots">
              ${Array.from({ length: state.maxRestarts }, (_, i) => {
                const used = i < state.crashTimestamps.length;
                return `<span class="lab-slot ${used ? 'is-used' : ''}">${used ? `panic @${state.crashTimestamps[i]}s` : 'free'}</span>`;
              }).join('')}
            </div>
          </div>

          <div class="lab-panel">
            <div class="lab-panel-head">
              <strong>${isRu ? 'Изоляция соседних ключей' : 'Sibling Key Isolation'}</strong>
              <span class="lab-status-badge is-ok">UNAFFECTED</span>
            </div>
            <p class="lab-note">
              ${formatCourseText(
                isRu
                  ? 'Соседний актор `order-043` живёт в том же 32-шардовом `Registry` и продолжает обрабатывать заказы даже при карантине `order-042`. Никакого каскадного падения дерева нет.'
                  : 'Sibling actor `order-043` lives in the same 32-shard `Registry` and keeps serving turns while `order-042` is quarantined. No cascading supervisor tree kill occurs.',
                locale,
              )}
            </p>
            <div class="lab-metrics">
              <div><span>${formatCourseText(isRu ? 'Доменные `Err`' : 'Domain `Err`', locale)}</span><strong>${state.domainErrors}</strong></div>
              <div><span>${formatCourseText('`CatchUnwind`', locale)}</span><strong>${state.panics}</strong></div>
              <div><span>${formatCourseText('`RestartLimit`', locale)}</span><strong>${state.rejectedLimit}</strong></div>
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
    const btn = ev.target instanceof Element ? ev.target.closest<HTMLElement>('button') : null;
    if (!btn) return;
    const pol = btn.dataset.policy as PanicPolicy | undefined;
    if (pol) {
      state = makeInitial(pol);
      render();
      return;
    }
    const act = btn.dataset.act;
    if (act === 'ok') sendOk();
    else if (act === 'err') sendDomainErr();
    else if (act === 'panic') sendPanic();
    else if (act === 'tick25') advanceTime(25);
    else if (act === 'unquarantine') unquarantine();
    else if (act === 'reset') {
      state = makeInitial(state.policy);
      render();
    }
  });

  render();
}
