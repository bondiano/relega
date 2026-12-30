import {
  markObserverCaseComplete,
  markObserverRootCauseDiagnosed,
  readCourseProgress,
} from './course-progress';
import { formatCourseText, stripCodeTicks } from './course-rich-text';
import { OBSERVER_CASES, pickCaseCopy, type ObserverCaseSpec } from './observer-cases';
import { escapeHtml } from './rich-text';
import { withBase, type Locale } from './site';

interface WasmGoalState {
  id: string;
  done: boolean;
}

interface WasmWorkstationState {
  case_id: string;
  active_screen: string;
  active_node: string;
  all_satisfied: boolean;
  goals: WasmGoalState[];
  chaos_flags?: {
    partitioned: boolean;
    crashed_node: number | null;
    disk_fault_armed: boolean;
  };
}

interface ObserverWasmModule {
  default: (input?: string | URL) => Promise<unknown>;
  mount_observer: (containerId: string, caseId: string, width: number, height: number) => void;
  observer_load_case: (caseId: string) => void;
  observer_reset_case: () => void;
  observer_send_key: (code: string, ctrl: boolean, shift: boolean) => void;
  observer_trigger_chaos: (action: string) => string;
  observer_set_options: (color: boolean, motion: boolean) => void;
  observer_state_json: () => string;
}

const SCREEN_CONTEXT_KEYS: Record<string, Array<{ label: string; code: string; shift?: boolean }>> = {
  hub: [
    { label: 'Enter', code: 'Enter' },
    { label: 'a Add', code: 'a' },
    { label: 'r Refresh', code: 'r' },
  ],
  overview: [
    { label: 'Enter Jump', code: 'Enter' },
    { label: '[ Prev', code: '[' },
    { label: '] Next', code: ']' },
    { label: 'r Refresh', code: 'r' },
  ],
  actors: [
    { label: 'f Filter', code: 'f' },
    { label: 'p Edit', code: 'p' },
    { label: 'i Inject', code: 'i' },
    { label: 'x Repro', code: 'x' },
    { label: 'U Unquar', code: 'U', shift: true },
    { label: 'c CancelWait', code: 'c' },
  ],
  routes: [
    { label: 's Sort', code: 's' },
    { label: 'Enter Actors', code: 'Enter' },
  ],
  durable: [
    { label: 'r Reconcile', code: 'r' },
    { label: 'y RetryHead', code: 'y' },
    { label: 'Enter Actor', code: 'Enter' },
  ],
  cluster: [
    { label: 'C Compact', code: 'C', shift: true },
    { label: 'D Drain', code: 'D', shift: true },
    { label: 'V Voters', code: 'V', shift: true },
    { label: 'S Sync', code: 'S', shift: true },
    { label: 'x Repro', code: 'x' },
  ],
  tap: [
    { label: 'Space Pause', code: ' ' },
    { label: '/ Filter', code: '/' },
    { label: 'g Global', code: 'g' },
    { label: 'G Tail', code: 'G', shift: true },
  ],
  agents: [
    { label: 'a Approve', code: 'a' },
    { label: 'x Reject', code: 'x' },
    { label: 'y Confirm', code: 'y' },
  ],
  channels: [
    { label: 'Enter Actor', code: 'Enter' },
    { label: 'y Copy', code: 'y' },
  ],
};

export async function mountObserverWorkstation(locale: Locale): Promise<void> {
  const isRu = locale === 'ru';
  const caseBar = document.getElementById('obs-case-pills');
  const dossierEl = document.getElementById('obs-dossier');
  const stageEl = document.getElementById('obs-stage');
  const stageBar = document.getElementById('obs-stage-bar');
  const workstationEl = document.getElementById('obs-workstation');
  const terminalHost = document.getElementById('obs-terminal');
  const loadingEl = document.getElementById('obs-loading');
  const chaosBar = document.getElementById('obs-chaos-bar');
  const chaosStatus = document.getElementById('obs-chaos-status');
  const keypadContext = document.getElementById('obs-keypad-context');
  const activeNodeBadge = document.getElementById('obs-active-node');

  if (!caseBar || !dossierEl || !terminalHost) return;

  let wasm: ObserverWasmModule | null = null;
  let currentCase: ObserverCaseSpec = resolveInitialCase();
  let colorEnabled = true;
  let motionEnabled = !window.matchMedia('(prefers-reduced-motion: reduce)').matches;
  let lastState: WasmWorkstationState | null = null;
  let lastScreen = '';
  let rootCauseChosen: number | null = null;

  function resolveInitialCase(): ObserverCaseSpec {
    const hash = window.location.hash.replace('#', '');
    return OBSERVER_CASES.find((c) => c.id === hash) ?? OBSERVER_CASES[0];
  }

  function focusTerminalCanvas() {
    const canvas = terminalHost?.querySelector('canvas');
    if (canvas instanceof HTMLElement) {
      canvas.focus();
    }
  }

  function renderCaseStrip() {
    const completed = new Set(readCourseProgress().observer.completed);
    caseBar!.innerHTML = OBSERVER_CASES.map((spec) => {
      const c = pickCaseCopy(spec, locale);
      const active = spec.id === currentCase.id ? 'is-active' : '';
      const done = !spec.isSandbox && completed.has(spec.id) ? 'is-done' : '';
      const sandbox = spec.isSandbox ? 'is-sandbox' : '';
      const badge = done ? '✓' : spec.num;
      return `<button type="button" class="obs-case-btn ${active} ${done} ${sandbox}" data-case-id="${spec.id}" title="${escapeHtml(stripCodeTicks(c.title))}">${escapeHtml(badge)} · ${escapeHtml(c.shortTitle)}</button>`;
    }).join('');
  }

  function renderDossier() {
    const c = pickCaseCopy(currentCase, locale);
    const goalStateMap = new Map((lastState?.goals ?? []).map((g) => [g.id, g.done]));
    const allDone = !currentCase.isSandbox && Boolean(lastState?.all_satisfied);
    const currentIdx = OBSERVER_CASES.findIndex((item) => item.id === currentCase.id);
    const nextCase =
      currentIdx >= 0 && currentIdx + 1 < OBSERVER_CASES.length
        ? OBSERVER_CASES[currentIdx + 1]
        : null;

    const goalsHtml =
      c.goals.length > 0
        ? `<ul class="obs-goals">
            ${c.goals
              .map((g) => {
                const ok = goalStateMap.get(g.id) ?? false;
                return `<li class="obs-goal ${ok ? 'is-done' : ''}">
                  <span class="obs-goal-mark">${ok ? '✓' : '·'}</span>
                  <span>${formatCourseText(g.label, locale)}</span>
                </li>`;
              })
              .join('')}
          </ul>`
        : '';

    const solvedHtml = allDone
      ? `<div class="obs-solved-banner">
          <span>${isRu ? 'Кейс решён и сохранён!' : 'Case solved & saved!'}</span>
          ${
            nextCase
              ? `<button type="button" class="btn-primary" style="padding:0.26rem 0.6rem;font-size:0.78rem" data-case-id="${nextCase.id}">${isRu ? 'Следующий →' : 'Next →'}</button>`
              : ''
          }
        </div>`
      : '';

    const rcHtml = c.rootCause
      ? `<div class="obs-rc-card">
          <strong>${isRu ? 'Диагностика первопричины (опционально):' : 'Root-cause check (optional):'} ${formatCourseText(c.rootCause.prompt, locale)}</strong>
          ${c.rootCause.options
            .map((opt, idx) => {
              const cls =
                rootCauseChosen === null
                  ? ''
                  : idx === c.rootCause!.correctIndex
                    ? 'is-correct'
                    : idx === rootCauseChosen
                      ? 'is-wrong'
                      : '';
              return `<button type="button" class="obs-rc-opt ${cls}" data-rc-idx="${idx}">${formatCourseText(opt, locale, { linkify: false, hover: true })}</button>`;
            })
            .join('')}
          ${
            rootCauseChosen !== null
              ? `<p class="obs-rc-explain">${formatCourseText(c.rootCause.explanation, locale)}</p>`
              : ''
          }
        </div>`
      : '';

    dossierEl!.innerHTML = `
      <div class="obs-dossier-head">
        <span class="obs-family-tag">${escapeHtml(currentCase.num)} · ${escapeHtml(c.family)}</span>
        <span>${isRu ? 'Живая автопроверка WASM' : 'Live WASM Invariant Check'}</span>
      </div>
      <h2>${formatCourseText(c.title, locale)}</h2>
      <p class="obs-brief">${formatCourseText(c.brief, locale)}</p>
      ${goalsHtml}
      ${solvedHtml}
      ${rcHtml}
      <details class="obs-details">
        <summary>${isRu ? 'Подсказки по шагам' : 'Step-by-step hints'}</summary>
        <ol class="obs-hints-list">
          ${c.hints.map((h) => `<li>${formatCourseText(h, locale)}</li>`).join('')}
        </ol>
      </details>
      <details class="obs-details" open>
        <summary>${isRu ? 'Хоткеи кейса' : 'Keybindings for this case'}</summary>
        <div class="obs-hotkeys">
          ${c.hotkeys
            .map(
              (hk) =>
                `<div class="obs-hotkey-row"><kbd>${escapeHtml(hk.key)}</kbd><span>${escapeHtml(hk.desc)}</span></div>`,
            )
            .join('')}
        </div>
      </details>
      <div class="obs-dossier-actions">
        <button type="button" class="btn-secondary" data-obs-act="reset">${isRu ? 'Сбросить кейс' : 'Reset case'}</button>
        <button type="button" class="btn-limestone" data-obs-act="focus">${isRu ? 'Фокус в TUI' : 'Focus TUI'}</button>
      </div>
    `;
  }

  function renderContextKeypad(screen: string) {
    if (!keypadContext) return;
    const keys = SCREEN_CONTEXT_KEYS[screen] ?? SCREEN_CONTEXT_KEYS.hub;
    keypadContext.innerHTML = keys
      .map(
        (k) =>
          `<button type="button" class="obs-key obs-key--accent" data-vkey="${escapeHtml(k.code)}" data-vshift="${k.shift ? '1' : '0'}">${escapeHtml(k.label)}</button>`,
      )
      .join('');
  }

  function syncFromWasm() {
    if (!wasm) return;
    try {
      const parsed = JSON.parse(wasm.observer_state_json()) as WasmWorkstationState;
      const prevGoalsJson = JSON.stringify(lastState?.goals ?? []);
      const nextGoalsJson = JSON.stringify(parsed.goals);
      const changed =
        prevGoalsJson !== nextGoalsJson ||
        lastState?.all_satisfied !== parsed.all_satisfied ||
        lastState?.case_id !== parsed.case_id;

      lastState = parsed;
      if (activeNodeBadge) {
        activeNodeBadge.textContent = `${parsed.active_node} · ${parsed.active_screen}`;
      }
      if (parsed.active_screen !== lastScreen) {
        lastScreen = parsed.active_screen;
        renderContextKeypad(lastScreen);
      }
      if (parsed.all_satisfied && !currentCase.isSandbox) {
        const done = readCourseProgress().observer.completed;
        if (!done.includes(currentCase.id)) {
          markObserverCaseComplete(currentCase.id);
          renderCaseStrip();
        }
      }
      if (changed) {
        renderDossier();
      }
    } catch {
      // Ignore transient parse errors while resetting.
    }
  }

  function selectCase(caseId: string) {
    const found = OBSERVER_CASES.find((c) => c.id === caseId);
    if (!found) return;
    currentCase = found;
    rootCauseChosen = null;
    lastState = null;
    if (window.location.hash !== `#${found.id}`) {
      window.history.replaceState(null, '', `#${found.id}`);
    }
    if (chaosBar) {
      chaosBar.hidden = !found.isSandbox;
    }
    if (chaosStatus) {
      chaosStatus.textContent = '';
    }
    if (wasm) {
      wasm.observer_load_case(found.id);
      syncFromWasm();
    }
    renderCaseStrip();
    renderDossier();
    focusTerminalCanvas();
  }

  // Prevent page scrolling or browser print dialog when typing inside the live TUI canvas.
  terminalHost.addEventListener(
    'keydown',
    (ev) => {
      const k = ev.key;
      if (
        k === 'Tab' ||
        k === ' ' ||
        k === 'ArrowUp' ||
        k === 'ArrowDown' ||
        k === 'ArrowLeft' ||
        k === 'ArrowRight' ||
        k === 'PageUp' ||
        k === 'PageDown' ||
        k === 'Backspace' ||
        (ev.ctrlKey && k.toLowerCase() === 'p') ||
        (ev.ctrlKey && k.toLowerCase() === 's')
      ) {
        ev.preventDefault();
      }
      if ((ev.metaKey || ev.ctrlKey) && k.toLowerCase() === 'k') {
        ev.stopPropagation();
      }
    },
    true,
  );

  terminalHost.addEventListener('focusin', () => {
    stageBar?.classList.add('is-focused');
  });
  terminalHost.addEventListener('focusout', () => {
    stageBar?.classList.remove('is-focused');
  });
  terminalHost.addEventListener('pointerdown', () => {
    focusTerminalCanvas();
  });

  document.addEventListener('click', (ev) => {
    if (!(ev.target instanceof Element)) return;

    const caseBtn = ev.target.closest<HTMLElement>('[data-case-id]');
    if (caseBtn?.dataset.caseId) {
      selectCase(caseBtn.dataset.caseId);
      return;
    }

    const rcBtn = ev.target.closest<HTMLElement>('[data-rc-idx]');
    if (rcBtn && currentCase.en.rootCause) {
      const idx = Number(rcBtn.dataset.rcIdx);
      rootCauseChosen = idx;
      const c = pickCaseCopy(currentCase, locale);
      if (c.rootCause && idx === c.rootCause.correctIndex) {
        markObserverRootCauseDiagnosed(currentCase.id);
      }
      renderDossier();
      return;
    }

    const vkeyBtn = ev.target.closest<HTMLElement>('[data-vkey]');
    if (vkeyBtn?.dataset.vkey && wasm) {
      const code = vkeyBtn.dataset.vkey;
      const ctrl = vkeyBtn.dataset.vctrl === '1';
      const shift = vkeyBtn.dataset.vshift === '1';
      wasm.observer_send_key(code, ctrl, shift);
      syncFromWasm();
      focusTerminalCanvas();
      return;
    }

    const chaosBtn = ev.target.closest<HTMLElement>('[data-chaos]');
    if (chaosBtn?.dataset.chaos && wasm) {
      const msg = wasm.observer_trigger_chaos(chaosBtn.dataset.chaos);
      if (chaosStatus) chaosStatus.textContent = msg;
      syncFromWasm();
      focusTerminalCanvas();
      return;
    }

    const actBtn = ev.target.closest<HTMLElement>('[data-obs-act]');
    if (!actBtn) return;
    const act = actBtn.dataset.obsAct;
    if (act === 'reset' && wasm) {
      wasm.observer_reset_case();
      rootCauseChosen = null;
      syncFromWasm();
      renderDossier();
      focusTerminalCanvas();
    } else if (act === 'focus') {
      focusTerminalCanvas();
    } else if (act === 'toggle-color') {
      colorEnabled = !colorEnabled;
      actBtn.classList.toggle('is-on', !colorEnabled);
      wasm?.observer_set_options(colorEnabled, motionEnabled);
      focusTerminalCanvas();
    } else if (act === 'toggle-motion') {
      motionEnabled = !motionEnabled;
      actBtn.classList.toggle('is-on', !motionEnabled);
      wasm?.observer_set_options(colorEnabled, motionEnabled);
      focusTerminalCanvas();
    } else if (act === 'toggle-expand') {
      workstationEl?.classList.toggle('is-expanded');
      actBtn.classList.toggle('is-on');
      focusTerminalCanvas();
    } else if (act === 'toggle-keypad') {
      stageEl?.classList.toggle('show-keypad');
      actBtn.classList.toggle('is-on');
    }
  });

  renderCaseStrip();
  renderDossier();
  renderContextKeypad('hub');
  if (chaosBar) chaosBar.hidden = !currentCase.isSandbox;

  try {
    const jsUrl = withBase('/wasm/observer/relega_observer_wasm.js');
    const wasmUrl = withBase('/wasm/observer/relega_observer_wasm_bg.wasm');
    const mod = (await import(/* @vite-ignore */ jsUrl)) as ObserverWasmModule;
    await mod.default(wasmUrl);
    wasm = mod;

    const rect = terminalHost.getBoundingClientRect();
    const width = Math.max(360, Math.floor((terminalHost.clientWidth || rect.width || 960) - 12));
    const height = Math.max(400, Math.floor((terminalHost.clientHeight || rect.height || 620) - 12));
    mod.mount_observer('obs-terminal', currentCase.id, width, height);
    mod.observer_set_options(colorEnabled, motionEnabled);

    if (loadingEl) loadingEl.hidden = true;
    syncFromWasm();
    focusTerminalCanvas();
    window.setInterval(syncFromWasm, 250);
  } catch (err) {
    if (loadingEl) {
      const detail = err instanceof Error ? err.message : String(err);
      loadingEl.innerHTML = isRu
        ? `<strong>Не удалось загрузить WASM-модуль relega-observer.</strong><span>Выполните <code>cargo relega book</code> для сборки WASM. (${escapeHtml(detail)})</span>`
        : `<strong>Failed to load relega-observer WASM bundle.</strong><span>Run <code>cargo relega book</code> to compile the browser TUI bundle. (${escapeHtml(detail)})</span>`;
    }
  }
}
