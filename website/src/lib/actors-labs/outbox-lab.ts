import { formatCourseText } from '../course-rich-text';
import type { Locale } from '../site';

type WriteMode = 'db_first' | 'queue_first' | 'relega_outbox';
type OutboxEffectState = 'pending' | 'claimed' | 'unknown' | 'delivered' | 'failed';

export function mountOutboxLab(container: HTMLElement, locale: Locale): void {
  const isRu = locale === 'ru';

  let mode: WriteMode = 'db_first';
  let crashAt = 1; // 0 = before step 1, 1 = between step 1 & 2, 2 = after step 2
  let effect1: OutboxEffectState = 'pending';
  let effect2Blocked = false;
  let effect2Delivered = false;
  let outboxLog = isRu
    ? 'Эффект #1 (payment_api) и зависимый эффект #2 (email_receipt) записаны атомарно в Tx 2.'
    : 'Effect #1 (payment_api) and dependent Effect #2 (email_receipt) committed atomically in Tx 2.';

  function evalDualWrite(): {
    steps: Array<{ label: string; done: boolean }>;
    tone: 'ok' | 'warn' | 'err';
    verdict: string;
    safe: boolean;
  } {
    if (mode === 'db_first') {
      const steps = [
        { label: isRu ? '1. Записать заказ в БД' : '1. Write order row to DB', done: crashAt >= 1 },
        {
          label: isRu ? '2. Отправить задачу в брокер/очередь' : '2. Publish job to broker/queue',
          done: crashAt >= 2,
        },
      ];
      if (crashAt === 1) {
        return {
          steps,
          tone: 'err',
          safe: false,
          verdict: isRu
            ? 'ТИХАЯ ПОТЕРЯ: заказ лежит в БД, но задача в очередь так и не попала. Повтор по ключу идемпотентности вернёт старый заказ и не создаст задачу.'
            : 'SILENT LOSS: order exists in DB, but the broker job was never published. Retrying with the same idempotency key sees the DB row and never enqueues the job.',
        };
      }
      return {
        steps,
        tone: 'ok',
        safe: false,
        verdict:
          crashAt === 0
            ? isRu
              ? 'Сбой до первой записи: клиент повторит запрос.'
              : 'Crash before first write: client safely retries.'
            : isRu
              ? 'Оба шага завершились. Сдвиньте ползунок на точку 1, чтобы увидеть сбой двойной записи.'
              : 'Both steps finished. Move the crash point to step 1 to trigger the dual-write fault.',
      };
    }

    if (mode === 'queue_first') {
      const steps = [
        {
          label: isRu ? '1. Отправить задачу в брокер/очередь' : '1. Publish job to broker/queue',
          done: crashAt >= 1,
        },
        { label: isRu ? '2. Записать заказ в БД' : '2. Write order row to DB', done: crashAt >= 2 },
      ];
      if (crashAt === 1) {
        return {
          steps,
          tone: 'err',
          safe: false,
          verdict: isRu
            ? 'ПРИЗРАК (GHOST JOB): воркер получил задачу для заказа, которого нет в БД.'
            : 'GHOST JOB: worker receives a job referencing an order row that does not exist in DB.',
        };
      }
      return {
        steps,
        tone: 'ok',
        safe: false,
        verdict:
          crashAt === 0
            ? isRu
              ? 'Сбой до первой записи: клиент повторит запрос.'
              : 'Crash before first write: client safely retries.'
            : isRu
              ? 'Оба шага завершились. Сдвиньте ползунок на точку 1, чтобы воспроизвести ghost job.'
              : 'Both steps finished. Move the crash point to step 1 to reproduce a ghost job.',
      };
    }

    const steps = [
      {
        label: isRu
          ? '1. Tx 2: снимок состояния + записи outbox в одной транзакции'
          : '1. Tx 2: state snapshot + outbox rows in one DB transaction',
        done: crashAt >= 1,
      },
      {
        label: isRu
          ? '2. Outbox Relay: зафиксировать `EffectStatus::Claimed` с эпохой -> вызвать внешнее API -> Delivered'
          : '2. Outbox Relay: fence `EffectStatus::Claimed` -> call external API -> mark Delivered',
        done: crashAt >= 2,
      },
    ];
    return {
      steps,
      tone: crashAt === 1 ? 'warn' : 'ok',
      safe: true,
      verdict:
        crashAt === 1
          ? isRu
            ? 'БЕЗОПАСНО: процесс упал после Tx 2, но outbox сохранился на диске. После рестарта relay доставит эффект.'
            : 'SAFE: process crashed after Tx 2, but outbox persisted atomically. Relay delivers it after restart.'
          : crashAt === 0
            ? isRu
              ? 'БЕЗОПАСНО: транзакция не зафиксирована; повтор по `receipt_key` выполнится чисто.'
              : 'SAFE: transaction rolled back; retry with `receipt_key` executes cleanly.'
            : isRu
              ? 'БЕЗОПАСНО: состояние и внешний эффект согласованы при любой точке сбоя.'
              : 'SAFE: state and external effects stay consistent across every crash point.',
    };
  }

  function resetOutboxFlow() {
    effect1 = 'pending';
    effect2Blocked = false;
    effect2Delivered = false;
    outboxLog = isRu
      ? 'Эффект #1 (payment_api, non-idempotent) и эффект #2 (email_receipt) ждут отправки.'
      : 'Effect #1 (payment_api, non-idempotent) and Effect #2 (email_receipt) are Pending.';
  }

  function render() {
    const dw = evalDualWrite();
    const modes: Array<{ id: WriteMode; label: string }> = [
      { id: 'db_first', label: isRu ? 'Сначала БД' : 'DB first' },
      { id: 'queue_first', label: isRu ? 'Сначала очередь' : 'Queue first' },
      { id: 'relega_outbox', label: 'Relega Tx 2 Outbox' },
    ];

    container.innerHTML = `
      <div class="lab-shell">
        <div class="lab-subhead">${isRu ? 'Часть 1. Матрица сбоя двойной записи' : 'Part 1. Dual-Write Crash Matrix'}</div>
        <div class="lab-toolbar">
          <div class="lab-seg">
            ${modes
              .map(
                (m) =>
                  `<button type="button" class="lab-seg-btn ${mode === m.id ? 'is-active' : ''}" data-mode="${m.id}">${m.label}</button>`,
              )
              .join('')}
          </div>
          <span class="lab-status-badge ${dw.safe ? 'is-ok' : 'is-err'}">
            ${dw.safe ? (isRu ? 'БЕЗОПАСНО ВО ВСЕХ ТОЧКАХ' : 'SAFE AT ALL CRASH POINTS') : isRu ? 'ОПАСНАЯ ТОЧКА СБОЯ' : 'UNSAFE CRASH POINT'}
          </span>
        </div>

        <div class="lab-slider-row">
          <label for="dw-crash-slider">
            ${isRu ? 'Точка SIGKILL:' : 'SIGKILL point:'}
            <strong>${crashAt === 0 ? (isRu ? '0 (до шага 1)' : '0 (before step 1)') : crashAt === 1 ? (isRu ? '1 (между шагами 1 и 2)' : '1 (between step 1 & 2)') : isRu ? '2 (после обоих шагов)' : '2 (after both steps)'}</strong>
          </label>
          <input id="dw-crash-slider" type="range" min="0" max="2" step="1" value="${crashAt}" data-slider="crash" />
        </div>

        <ol class="lab-checklist">
          ${dw.steps
            .map(
              (s) =>
                `<li class="${s.done ? 'is-done' : 'is-missed'}">${s.done ? '✓' : '✕'} ${formatCourseText(s.label, locale)}</li>`,
            )
            .join('')}
        </ol>

        <div class="lab-log-row lab-log-row--${dw.tone}">${formatCourseText(dw.verdict, locale)}</div>

        <div class="lab-subhead" style="margin-top:1.15rem">
          ${isRu ? 'Часть 2. Fenced Outbox и fail-closed Unknown в Relega' : 'Part 2. Fenced Outbox & Fail-Closed Unknown in Relega'}
        </div>

        <div class="lab-controls-row">
          <button type="button" class="btn-primary lab-btn" data-ob="claim" ${effect1 === 'pending' ? '' : 'disabled'}>1. claim_next_effect</button>
          <button type="button" class="btn-limestone lab-btn lab-btn--danger" data-ob="crash_unknown" ${effect1 === 'claimed' ? '' : 'disabled'}>2. TCP Reset -> Unknown</button>
          <button type="button" class="btn-limestone lab-btn" data-ob="try_next">${isRu ? 'Попытаться отправить #2' : 'Try claiming #2'}</button>
          <button type="button" class="btn-limestone lab-btn" data-ob="reconcile_ok" ${effect1 === 'unknown' ? '' : 'disabled'}>ReconcileAction::ConfirmDelivered</button>
          <button type="button" class="btn-limestone lab-btn" data-ob="reconcile_requeue" ${effect1 === 'unknown' ? '' : 'disabled'}>ReconcileAction::RequeuePending</button>
          <button type="button" class="btn-secondary lab-btn" data-ob="reset_ob">${isRu ? 'Сброс' : 'Reset'}</button>
        </div>

        <div class="lab-grid-2">
          <div class="lab-panel">
            <div class="lab-panel-head">
              <strong>Effect #1 · payment_api</strong>
              <span class="lab-status-badge ${effect1 === 'unknown' ? 'is-err' : effect1 === 'delivered' ? 'is-ok' : 'is-warn'}">${effect1.toUpperCase()}</span>
            </div>
            <p class="lab-note">
              ${formatCourseText(
                isRu
                  ? 'Перед сетевым вызовом Relega записывает `EffectStatus::Claimed` с `(owner_id, owner_epoch)`. При обрыве связи результат неизвестен, поэтому эффект переходит в `EffectStatus::Unknown` и не повторяется вслепую.'
                  : 'Before calling the payment API, Relega writes `EffectStatus::Claimed` fenced by `(owner_id, owner_epoch)`. On TCP reset the outcome is ambiguous, so it transitions to `EffectStatus::Unknown` rather than blindly double-charging.',
                locale,
              )}
            </p>
          </div>

          <div class="lab-panel">
            <div class="lab-panel-head">
              <strong>Effect #2 · email_receipt</strong>
              <span class="lab-status-badge ${effect2Delivered ? 'is-ok' : effect2Blocked ? 'is-err' : 'is-warn'}">
                ${effect2Delivered ? 'DELIVERED' : effect2Blocked ? 'BLOCKED_BY_UNKNOWN' : 'PENDING'}
              </span>
            </div>
            <p class="lab-note">
              ${formatCourseText(
                isRu
                  ? 'Зависимые эффекты того же адреса блокируются fail-closed (`DurableError::BlockedByUnknown`), пока оператор не сверит платёж и не выполнит `reconcile_unknown`.'
                  : 'Dependent effects for the same address fail closed (`DurableError::BlockedByUnknown`) until an operator verifies the payment and calls `reconcile_unknown` for Effect #1.',
                locale,
              )}
            </p>
          </div>
        </div>

        <div class="lab-log-row lab-log-row--${effect1 === 'unknown' || effect2Blocked ? 'err' : effect2Delivered ? 'ok' : 'info'}">
          ${formatCourseText(outboxLog, locale)}
        </div>
      </div>
    `;
  }

  container.addEventListener('click', (ev) => {
    const btn = ev.target instanceof Element ? ev.target.closest<HTMLElement>('button') : null;
    if (!btn) return;
    const m = btn.dataset.mode as WriteMode | undefined;
    if (m) {
      mode = m;
      render();
      return;
    }
    const ob = btn.dataset.ob;
    if (ob === 'claim' && effect1 === 'pending') {
      effect1 = 'claimed';
      outboxLog = isRu
        ? 'Effect #1 переведён в `EffectStatus::Claimed` с проверкой эпохи. Теперь вызовите TCP Reset, чтобы имитировать потерю ответа от платёжного шлюза.'
        : 'Effect #1 fenced as `EffectStatus::Claimed`. Trigger TCP Reset to simulate losing the payment API HTTP response.';
    } else if (ob === 'crash_unknown' && effect1 === 'claimed') {
      effect1 = 'unknown';
      outboxLog = isRu
        ? '`mark_effect_unknown`: статус `EffectStatus::Unknown`. Повторная отправка вслепую запрещена (риск двойного списания).'
        : '`mark_effect_unknown`: status is now `EffectStatus::Unknown`. Automatic blind retry is blocked to prevent double-charge.';
    } else if (ob === 'try_next') {
      if (effect1 === 'unknown') {
        effect2Blocked = true;
        outboxLog = isRu
          ? '`DurableError::BlockedByUnknown`: нельзя отправить чек (#2), пока статус платежа (#1) в `Unknown`.'
          : '`DurableError::BlockedByUnknown`: cannot send receipt (#2) while payment (#1) is `Unknown`.';
      } else if (effect1 === 'delivered') {
        effect2Blocked = false;
        effect2Delivered = true;
        outboxLog = isRu
          ? 'Effect #2 (email_receipt) успешно доставлен после подтверждения #1.'
          : 'Effect #2 (email_receipt) delivered cleanly after #1 was confirmed.';
      } else {
        outboxLog = isRu
          ? 'Сначала завершите или переведите в `Unknown` эффект #1 (строгий FIFO-порядок).'
          : 'Complete or resolve Effect #1 first (strict per-address FIFO order).';
      }
    } else if (ob === 'reconcile_ok' && effect1 === 'unknown') {
      effect1 = 'delivered';
      effect2Blocked = false;
      outboxLog = isRu
        ? '`reconcile_unknown(ConfirmDelivered)`: платёж подтверждён в платёжном шлюзе, блокировка снята. Теперь можно отправить #2.'
        : '`reconcile_unknown(ConfirmDelivered)`: charge verified at the payment gateway, blocker cleared. Effect #2 can now proceed.';
    } else if (ob === 'reconcile_requeue' && effect1 === 'unknown') {
      effect1 = 'pending';
      effect2Blocked = false;
      outboxLog = isRu
        ? '`reconcile_unknown(RequeuePending)`: убедились, что платёжный шлюз не принял запрос, эффект возвращён в Pending.'
        : '`reconcile_unknown(RequeuePending)`: confirmed absent at the payment gateway, effect returned to Pending.';
    } else if (ob === 'reset_ob') {
      resetOutboxFlow();
    }
    render();
  });

  container.addEventListener('input', (ev) => {
    const inp = ev.target instanceof HTMLInputElement ? ev.target : null;
    if (inp?.dataset.slider === 'crash') {
      crashAt = Number(inp.value);
      render();
    }
  });

  render();
}
