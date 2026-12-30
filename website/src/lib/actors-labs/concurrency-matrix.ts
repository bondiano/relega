import { formatCourseText } from '../course-rich-text';
import { escapeHtml } from '../rich-text';
import type { Locale } from '../site';

type ModelKey = 'actors' | 'stm' | 'csp' | 'locks';
type Grade = 'good' | 'mixed' | 'bad';

interface AxisRow {
  axis: string;
  cells: Record<ModelKey, { grade: Grade; text: string }>;
}

interface ScenarioItem {
  id: string;
  label: string;
  recommended: ModelKey;
  why: string;
}

export function mountConcurrencyMatrixLab(container: HTMLElement, locale: Locale): void {
  const isRu = locale === 'ru';

  const models: Array<{ key: ModelKey; label: string }> = [
    { key: 'actors', label: isRu ? 'Акторы (Relega / BEAM)' : 'Actors (Relega / BEAM)' },
    { key: 'stm', label: 'STM' },
    { key: 'csp', label: isRu ? 'Каналы / CSP' : 'Channels / CSP' },
    { key: 'locks', label: 'Arc<RwLock / Mutex>' },
  ];

  const rows: AxisRow[] = isRu
    ? [
        {
          axis: 'Атомарность нескольких сущностей',
          cells: {
            actors: { grade: 'bad', text: 'Нужны саги, 2PC или единый шард' },
            stm: { grade: 'good', text: 'Составные транзакции в памяти' },
            csp: { grade: 'bad', text: 'Координация вручную' },
            locks: { grade: 'mixed', text: 'Риск дедлока из-за порядка захвата' },
          },
        },
        {
          axis: 'Изоляция сбоев и карантин',
          cells: {
            actors: { grade: 'good', text: '`CatchUnwind`, `RestartBudget`, Quarantine' },
            stm: { grade: 'mixed', text: 'Откат памяти, но нет жизненного цикла' },
            csp: { grade: 'bad', text: 'Паника рвёт канал без политики перезапуска' },
            locks: { grade: 'bad', text: '`PoisonError` заражает общий мьютекс' },
          },
        },
        {
          axis: 'Распределение по узлам',
          cells: {
            actors: { grade: 'good', text: 'Прозрачная адресация по ключу + Paxos' },
            stm: { grade: 'bad', text: 'Только один процесс' },
            csp: { grade: 'mixed', text: 'Локальные каналы; сеть строится отдельно' },
            locks: { grade: 'bad', text: 'Только общая память одного процесса' },
          },
        },
        {
          axis: 'Параллельное чтение (read-heavy)',
          cells: {
            actors: { grade: 'bad', text: 'Очередь сериализует даже чтения' },
            stm: { grade: 'good', text: 'Свободное чтение без блокировок' },
            csp: { grade: 'mixed', text: 'Зависит от архитектуры конвейера' },
            locks: { grade: 'good', text: '`RwLock` / `ArcSwap` без сериализации' },
          },
        },
        {
          axis: 'Потоковый конвейер с backpressure',
          cells: {
            actors: { grade: 'mixed', text: 'Нужны bounded mailbox и бюджеты' },
            stm: { grade: 'mixed', text: 'Через ограниченные STM-очереди' },
            csp: { grade: 'good', text: 'Нативные bounded каналы и `Stream`' },
            locks: { grade: 'bad', text: 'Нужны `Condvar` и ручные очереди' },
          },
        },
        {
          axis: 'Защита от гонок данных',
          cells: {
            actors: { grade: 'good', text: 'Один владелец состояния на уровне модели' },
            stm: { grade: 'good', text: 'Оптимистичная изоляция на уровне типов' },
            csp: { grade: 'good', text: 'Передача владения через канал' },
            locks: { grade: 'mixed', text: 'Rust защищает память, но не бизнес-инвариант' },
          },
        },
        {
          axis: 'Риск взаимных блокировок (deadlock)',
          cells: {
            actors: { grade: 'mixed', text: 'Возможен при цикле `ask` A <-> B' },
            stm: { grade: 'good', text: 'Нет блокировок, автоматический retry' },
            csp: { grade: 'mixed', text: 'Возможен при цикле каналов без буфера' },
            locks: { grade: 'bad', text: 'Классический lock-order inversion' },
          },
        },
        {
          axis: 'Простота локального анализа кода',
          cells: {
            actors: { grade: 'good', text: 'Чистый последовательный `decide -> evolve`' },
            stm: { grade: 'good', text: 'Декларативные транзакции без побочных эффектов' },
            csp: { grade: 'mixed', text: 'Ветки `select!` быстро усложняются' },
            locks: { grade: 'bad', text: 'Критические секции размазаны по коду' },
          },
        },
      ]
    : [
        {
          axis: 'Multi-entity atomicity',
          cells: {
            actors: { grade: 'bad', text: 'Needs saga, 2PC, or co-located shard' },
            stm: { grade: 'good', text: 'Composable in-memory transactions' },
            csp: { grade: 'bad', text: 'Manual cross-channel coordination' },
            locks: { grade: 'mixed', text: 'Lock-order deadlock hazard' },
          },
        },
        {
          axis: 'Fault isolation & quarantine',
          cells: {
            actors: { grade: 'good', text: '`CatchUnwind`, `RestartBudget`, Quarantine' },
            stm: { grade: 'mixed', text: 'Rolls back memory, no lifecycle control' },
            csp: { grade: 'bad', text: 'Panic drops channel without restart policy' },
            locks: { grade: 'bad', text: '`PoisonError` taints shared mutex' },
          },
        },
        {
          axis: 'Multi-node distribution',
          cells: {
            actors: { grade: 'good', text: 'Keyed location transparency + Paxos' },
            stm: { grade: 'bad', text: 'Single process only' },
            csp: { grade: 'mixed', text: 'Local channels; network bolted on' },
            locks: { grade: 'bad', text: 'Shared memory on one host only' },
          },
        },
        {
          axis: 'Read-heavy shared cache',
          cells: {
            actors: { grade: 'bad', text: 'Mailbox serializes even pure reads' },
            stm: { grade: 'good', text: 'Lock-free optimistic reads' },
            csp: { grade: 'mixed', text: 'Depends on fan-out topology' },
            locks: { grade: 'good', text: '`RwLock` / `ArcSwap` with concurrent readers' },
          },
        },
        {
          axis: 'Buffered stage pipeline',
          cells: {
            actors: { grade: 'mixed', text: 'Requires bounded queues & budgets' },
            stm: { grade: 'mixed', text: 'Via bounded STM queues' },
            csp: { grade: 'good', text: 'Native bounded channels & `Stream`' },
            locks: { grade: 'bad', text: 'Manual `Condvar` & queue plumbing' },
          },
        },
        {
          axis: 'Data-race safety',
          cells: {
            actors: { grade: 'good', text: 'Single state owner by construction' },
            stm: { grade: 'good', text: 'Typed transactional variables' },
            csp: { grade: 'good', text: 'Ownership transferred over channel' },
            locks: { grade: 'mixed', text: 'Rust prevents UB, not TOCTOU logic races' },
          },
        },
        {
          axis: 'Deadlock proneness',
          cells: {
            actors: { grade: 'mixed', text: 'Possible via cyclic `ask` A <-> B' },
            stm: { grade: 'good', text: 'Lock-free optimistic retry' },
            csp: { grade: 'mixed', text: 'Possible on unbuffered channel cycles' },
            locks: { grade: 'bad', text: 'Classic lock-order inversion' },
          },
        },
        {
          axis: 'Reasoning simplicity',
          cells: {
            actors: { grade: 'good', text: 'Sequential pure `decide -> evolve`' },
            stm: { grade: 'good', text: 'Pure atomic blocks' },
            csp: { grade: 'mixed', text: 'Complex `select!` branches grow fast' },
            locks: { grade: 'bad', text: 'Critical sections scattered across callers' },
          },
        },
      ];

  const scenarios: ScenarioItem[] = isRu
    ? [
        {
          id: 'sessions',
          label: 'Диалоги, заказы и боты по ключу',
          recommended: 'actors',
          why: 'Каждый пользователь или заказ получает изолированное состояние, последовательную очередь ходов, durable outbox и при необходимости миграцию между узлами.',
        },
        {
          id: 'cache',
          label: 'Справочник с 99% чтений',
          recommended: 'locks',
          why: 'Актор превратит параллельные чтения в узкую последовательную очередь. Здесь быстрее и проще `Arc<RwLock>` или `ArcSwap`.',
        },
        {
          id: 'pipeline',
          label: 'ETL-конвейер с этапами обработки',
          recommended: 'csp',
          why: 'Потоковые преобразования без долгоживущего состояния по ключу чище выражаются через bounded каналы и `tokio_stream` / Rayon.',
        },
        {
          id: 'atomic',
          label: 'Атомарный обмен двух ячеек в памяти',
          recommended: 'stm',
          why: 'В одном процессе STM позволяет скомпоновать транзакцию над несколькими ячейками без саг и риска lock-order deadlock.',
        },
        {
          id: 'cluster',
          label: 'Кластерные сущности на нескольких машинах',
          recommended: 'actors',
          why: 'Почтовый ящик по ключу естественно ложится на репликацию лога (`relega-cluster`), эпохи владения (fencing) и handoff.',
        },
        {
          id: 'faults',
          label: 'Изоляция паник проблемных клиентов',
          recommended: 'actors',
          why: '`CatchUnwind` + `RestartBudget` + Quarantine изолируют сбойный ключ, не затрагивая остальные тысячи активных сущностей.',
        },
      ]
    : [
        {
          id: 'sessions',
          label: 'Keyed orders, dialogs & bots',
          recommended: 'actors',
          why: 'Each user or order gets isolated state, sequential FIFO turns, durable outbox delivery, and optional cluster handoff.',
        },
        {
          id: 'cache',
          label: '99% read-heavy lookup cache',
          recommended: 'locks',
          why: 'An actor serializes concurrent reads behind one mailbox. `Arc<RwLock>` or `ArcSwap` is simpler and dramatically faster.',
        },
        {
          id: 'pipeline',
          label: 'Stateless ETL stage pipeline',
          recommended: 'csp',
          why: 'Streaming transforms with backpressure and no per-key state fit bounded channels, `Stream`, or Rayon better than actors.',
        },
        {
          id: 'atomic',
          label: 'In-memory multi-cell swap',
          recommended: 'stm',
          why: 'Within one process, STM composes atomic updates across multiple cells without sagas or lock-order deadlocks.',
        },
        {
          id: 'cluster',
          label: 'Stateful entities across machines',
          recommended: 'actors',
          why: 'Keyed mailboxes map directly to replicated logs (`relega-cluster`), fencing epochs, and safe cross-node handoff.',
        },
        {
          id: 'faults',
          label: 'Isolating crashing tenant keys',
          recommended: 'actors',
          why: '`CatchUnwind`, `RestartBudget`, and Quarantine isolate one failing key without taking down thousands of healthy siblings.',
        },
      ];

  let selectedId = scenarios[0].id;

  function render() {
    const active = scenarios.find((s) => s.id === selectedId) ?? scenarios[0];
    const recLabel = models.find((m) => m.key === active.recommended)?.label ?? active.recommended;

    container.innerHTML = `
      <div class="lab-shell">
        <div class="lab-subhead">${isRu ? 'Выберите инженерную задачу:' : 'Pick an engineering workload:'}</div>
        <div class="lab-controls-row">
          ${scenarios
            .map(
              (s) =>
                `<button type="button" class="lab-seg-btn ${s.id === active.id ? 'is-active' : ''}" data-scn="${s.id}">${escapeHtml(s.label)}</button>`,
            )
            .join('')}
        </div>

        <div class="lab-verdict">
          <strong>${isRu ? `Рекомендация: ${recLabel}` : `Recommended: ${recLabel}`}</strong>
          <p>${formatCourseText(active.why, locale)}</p>
        </div>

        <div class="lab-table-wrap">
          <table class="lab-matrix">
            <thead>
              <tr>
                <th>${isRu ? 'Критерий' : 'Axis'}</th>
                ${models
                  .map(
                    (m) =>
                      `<th class="${m.key === active.recommended ? 'is-rec' : ''}">${escapeHtml(m.label)}</th>`,
                  )
                  .join('')}
              </tr>
            </thead>
            <tbody>
              ${rows
                .map(
                  (r) => `
                  <tr>
                    <th>${escapeHtml(r.axis)}</th>
                    ${models
                      .map((m) => {
                        const c = r.cells[m.key];
                        return `<td class="lab-grade--${c.grade} ${m.key === active.recommended ? 'is-rec' : ''}">${formatCourseText(c.text, locale)}</td>`;
                      })
                      .join('')}
                  </tr>
                `,
                )
                .join('')}
            </tbody>
          </table>
        </div>
      </div>
    `;
  }

  container.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest<HTMLElement>('[data-scn]') : null;
    if (!btn?.dataset.scn) return;
    selectedId = btn.dataset.scn;
    render();
  });

  render();
}
