import {
  ARCH_DATA,
  ARCH_DIFF_FIXTURE,
  ARCH_DOC_ROUTES,
  type ArchFlow,
  type ArchLayer,
} from './atlas-data';
import { atlasIcon } from './atlas-icons';
import { escapeHtml, formatRichText } from './rich-text';
import { GITHUB_REPO, syncLocaleHashLinks, withBase, type Locale } from './site';

interface LedgerAccount {
  id: string;
  name: string;
  debitsPosted: number;
  debitsPending: number;
  creditsPosted: number;
  creditsPending: number;
}

interface LedgerLogItem {
  tag: 'ok' | 'dup' | 'err' | 'warn';
  code: string;
  text: string;
}

interface LedgerState {
  scenario: 'transfer' | 'twophase' | 'linked';
  accounts: Record<string, LedgerAccount>;
  receipts: Record<string, { amount: number; seq: number }>;
  pendingHold: { id: string; amount: number; active: boolean } | null;
  seq: number;
  outboxUnknown: boolean;
  log: LedgerLogItem[];
}

export function mountArchitecture(locale: Locale) {
  const bundle = ARCH_DATA[locale];
  const { layers, approaches, ledgerScenarios, flows, nav, ui } = bundle;
  const docPrefix = locale === 'ru' ? withBase('/ru/docs/') : withBase('/docs/');
  const platesBase = withBase('/assets/plates/');

  let highlighted: { approaches: Record<string, string>; ledgers: Record<string, string> } = {
    approaches: {},
    ledgers: {},
  };
  try {
    const raw = document.getElementById('arch-highlighted-code')?.textContent;
    if (raw) highlighted = JSON.parse(raw);
  } catch {}

  const $ = <T extends Element = HTMLElement>(sel: string): T | null =>
    document.querySelector<T>(sel);
  const byId = <T extends { id: string }>(list: T[], id?: string): T | undefined =>
    list.find((item) => item.id === id);

  const page = $('#page');
  const searchDialog = $<HTMLDialogElement>('#search');
  const navEl = $('#navigation');
  const queryEl = $<HTMLInputElement>('#query');
  const hitsEl = $('#hits');
  const toastEl = $('#toast');
  if (!page || !searchDialog || !navEl || !queryEl || !hitsEl || !toastEl) return;

  let section = 'map';
  let activeLayer: ArchLayer | null = null;
  let activeFlow: ArchFlow | null = null;
  let step = 0;
  let mapView: 'stack' | 'routes' = 'stack';
  let autoplay = false;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let searchItems: Array<{ title: string; type: string; url: string; rank: number }> = [];
  let searchIndex = 0;

  function freshLedger(scenario: 'transfer' | 'twophase' | 'linked'): LedgerState {
    const isRu = locale === 'ru';
    return {
      scenario,
      seq: 1,
      pendingHold: null,
      outboxUnknown: false,
      receipts: {},
      accounts: {
        treasury: {
          id: 'acct#001',
          name: isRu ? 'Казначейство (Mint)' : 'Treasury (Mint)',
          debitsPosted: 1500,
          debitsPending: 0,
          creditsPosted: 0,
          creditsPending: 0,
        },
        alice: {
          id: 'acct#104',
          name: isRu ? 'Алиса (User)' : 'Alice (User)',
          debitsPosted: 0,
          debitsPending: 0,
          creditsPosted: 1000,
          creditsPending: 0,
        },
        bob: {
          id: 'acct#209',
          name: isRu ? 'Боб / Мерчант' : 'Bob / Merchant',
          debitsPosted: 0,
          debitsPending: 0,
          creditsPosted: 500,
          creditsPending: 0,
        },
        fee: {
          id: 'acct#999',
          name: isRu ? 'Комиссия (Fee)' : 'Platform Fee',
          debitsPosted: 0,
          debitsPending: 0,
          creditsPosted: 0,
          creditsPending: 0,
        },
      },
      log: [
        {
          tag: 'ok',
          code: 'GENESIS',
          text: isRu
            ? 'Начальный баланс: Treasury(-1500) → Alice(+1000), Bob(+500). Инвариант ΣD = ΣC = 1500.'
            : 'Genesis balances: Treasury(-1500) → Alice(+1000), Bob(+500). Invariant ΣD = ΣC = 1500.',
        },
      ],
    };
  }

  let ledger: LedgerState = freshLedger('transfer');

  function availOf(a: LedgerAccount): number {
    return a.creditsPosted - a.debitsPosted - a.debitsPending;
  }

  function sumLedger(): { debits: number; credits: number; balanced: boolean } {
    const vals = Object.values(ledger.accounts);
    const debits = vals.reduce((s, a) => s + a.debitsPosted, 0);
    const credits = vals.reduce((s, a) => s + a.creditsPosted, 0);
    return { debits, credits, balanced: debits === credits };
  }

  function runLedgerAction(act: string) {
    const isRu = locale === 'ru';
    const alice = ledger.accounts.alice;
    const bob = ledger.accounts.bob;
    const fee = ledger.accounts.fee;

    if (act === 'ledger-reset') {
      ledger = freshLedger(ledger.scenario);
      renderLedgerView();
      return;
    }

    if (act === 'tx-send-250') {
      const key = '0xA1F0_0001';
      if (ledger.receipts[key]) {
        ledger.log.unshift({
          tag: 'dup',
          code: 'DUPLICATE',
          text: isRu
            ? `TransferId ${key} уже зафиксирован в seq=${ledger.receipts[key].seq}. Повторного списания нет.`
            : `TransferId ${key} already committed at seq=${ledger.receipts[key].seq}. Zero double-debit.`,
        });
      } else if (availOf(alice) < 250) {
        ledger.log.unshift({
          tag: 'err',
          code: 'EXCEEDS_CREDITS',
          text: isRu ? 'Отказ decide(): недостаточно доступных средств у Алисы.' : 'Refused by decide(): insufficient available balance.',
        });
      } else {
        alice.debitsPosted += 250;
        bob.creditsPosted += 250;
        ledger.seq += 1;
        ledger.receipts[key] = { amount: 250, seq: ledger.seq };
        ledger.log.unshift({
          tag: 'ok',
          code: `POSTED #${ledger.seq}`,
          text: isRu
            ? `id=${key}: Alice(-250) → Bob(+250). Квитанция и состояние сохранены атомарно.`
            : `id=${key}: Alice(-250) → Bob(+250). State & receipt committed atomically.`,
        });
      }
    } else if (act === 'tx-replay-dup') {
      const key = '0xA1F0_0001';
      const prev = ledger.receipts[key];
      if (!prev) {
        ledger.log.unshift({
          tag: 'warn',
          code: 'HINT',
          text: isRu
            ? 'Сначала выполните перевод #1 (250), чтобы смоделировать повтор сетевого пакета.'
            : 'Execute transfer #1 (250) first to simulate a duplicate network retry.',
        });
      } else {
        ledger.log.unshift({
          tag: 'dup',
          code: 'RECEIPT::DUPLICATE',
          text: isRu
            ? `Повтор пакета id=${key} (сумма 250) перехвачен по квитанции seq=${prev.seq}. Балансы не изменились.`
            : `Retry packet id=${key} (amount 250) intercepted by receipt seq=${prev.seq}. Balances untouched.`,
        });
      }
    } else if (act === 'tx-replay-tamper') {
      const key = '0xA1F0_0001';
      const prev = ledger.receipts[key];
      if (!prev) {
        ledger.log.unshift({
          tag: 'warn',
          code: 'HINT',
          text: isRu
            ? 'Сначала выполните перевод #1 (250), затем повторите с подменённой суммой.'
            : 'Execute transfer #1 (250) first, then replay with a tampered payload.',
        });
      } else {
        ledger.log.unshift({
          tag: 'err',
          code: 'RECEIPT::CONFLICT',
          text: isRu
            ? `Тот же id=${key}, но сумма 999 != ${prev.amount}! Актор отклонил конфликтную мутацию без изменения состояния.`
            : `Same id=${key}, mutated amount 999 != ${prev.amount}! Actor rejected Conflict with zero mutation.`,
        });
      }
    } else if (act === 'tx-hold-400') {
      if (ledger.pendingHold?.active) {
        ledger.log.unshift({
          tag: 'warn',
          code: 'ALREADY_PENDING',
          text: isRu
            ? `Холд ${ledger.pendingHold.id} уже активен — подтвердите (Post) или отмените (Void) его.`
            : `Hold ${ledger.pendingHold.id} is already active — Post or Void it first.`,
        });
      } else if (availOf(alice) < 400) {
        ledger.log.unshift({
          tag: 'err',
          code: 'EXCEEDS_CREDITS',
          text: isRu ? 'Недостаточно доступного баланса для холда 400.' : 'Insufficient available balance to reserve 400.',
        });
      } else {
        alice.debitsPending += 400;
        bob.creditsPending += 400;
        ledger.seq += 1;
        ledger.pendingHold = { id: `0xHOLD_${ledger.seq}`, amount: 400, active: true };
        ledger.log.unshift({
          tag: 'warn',
          code: `PENDING #${ledger.seq}`,
          text: isRu
            ? `Холд ${ledger.pendingHold.id}: 400 заблокированы в debits_pending. Доступно у Алисы: ${availOf(alice)}.`
            : `Hold ${ledger.pendingHold.id}: 400 locked in debits_pending. Alice available: ${availOf(alice)}.`,
        });
      }
    } else if (act === 'tx-spend-700') {
      if (availOf(alice) < 700) {
        ledger.log.unshift({
          tag: 'err',
          code: 'EXCEEDS_CREDITS',
          text: isRu
            ? `Попытка списать 700 отклонена: доступно лишь ${availOf(alice)} (холд защищает баланс от двойной траты!).`
            : `Attempt to spend 700 rejected: only ${availOf(alice)} available (pending hold blocks overspend!).`,
        });
      } else {
        alice.debitsPosted += 700;
        bob.creditsPosted += 700;
        ledger.seq += 1;
        ledger.log.unshift({
          tag: 'ok',
          code: `POSTED #${ledger.seq}`,
          text: isRu ? 'Списание 700 прошло успешно (активного холда не было).' : 'Spend 700 posted (no active hold blocked it).',
        });
      }
    } else if (act === 'tx-post-hold') {
      if (!ledger.pendingHold?.active) {
        ledger.log.unshift({
          tag: 'warn',
          code: 'NO_HOLD',
          text: isRu ? 'Нет активного холда. Сначала нажмите «1. Зарезервировать 400».' : 'No active hold. Click Reserve 400 first.',
        });
      } else {
        const amt = ledger.pendingHold.amount;
        alice.debitsPending -= amt;
        bob.creditsPending -= amt;
        alice.debitsPosted += amt;
        bob.creditsPosted += amt;
        ledger.pendingHold.active = false;
        ledger.seq += 1;
        ledger.log.unshift({
          tag: 'ok',
          code: `POST_PENDING #${ledger.seq}`,
          text: isRu
            ? `Холд ${ledger.pendingHold.id} финализирован: 400 переведены из pending в posted.`
            : `Hold ${ledger.pendingHold.id} finalized: 400 moved from pending to posted.`,
        });
      }
    } else if (act === 'tx-void-hold') {
      if (!ledger.pendingHold?.active) {
        ledger.log.unshift({
          tag: 'warn',
          code: 'NO_HOLD',
          text: isRu ? 'Нет активного холда для отмены.' : 'No active hold to void.',
        });
      } else {
        const amt = ledger.pendingHold.amount;
        alice.debitsPending -= amt;
        bob.creditsPending -= amt;
        ledger.pendingHold.active = false;
        ledger.seq += 1;
        ledger.log.unshift({
          tag: 'dup',
          code: `VOID_PENDING #${ledger.seq}`,
          text: isRu
            ? `Холд ${ledger.pendingHold.id} отменён: 400 вернулись в доступный баланс Алисы (${availOf(alice)}).`
            : `Hold ${ledger.pendingHold.id} voided: 400 returned to Alice available balance (${availOf(alice)}).`,
        });
      }
    } else if (act === 'tx-linked-ok') {
      if (availOf(alice) < 315) {
        ledger.log.unshift({
          tag: 'err',
          code: 'LINKED_ABORT',
          text: isRu
            ? `Вся связка (300 + 15 = 315) откатилась атомарно: доступно ${availOf(alice)}. Ни один счёт не изменён.`
            : `Entire linked chain (300 + 15 = 315) rolled back atomically: only ${availOf(alice)} available.`,
        });
      } else {
        alice.debitsPosted += 315;
        bob.creditsPosted += 300;
        fee.creditsPosted += 15;
        ledger.seq += 1;
        ledger.log.unshift({
          tag: 'ok',
          code: `LINKED_COMMIT #${ledger.seq}`,
          text: isRu
            ? 'Linked-пачка: Alice(-315) → Bob(+300) + Fee(+15) зафиксирована одной транзакцией.'
            : 'Linked batch: Alice(-315) → Bob(+300) + Fee(+15) committed in one atomic transaction.',
        });
      }
    } else if (act === 'tx-linked-fail') {
      ledger.log.unshift({
        tag: 'err',
        code: 'LINKED_ROLLBACK',
        text: isRu
          ? 'Leg 1 (Alice → Bob: 600) прошёл проверку, но Leg 2 (Alice → Fee: 900) превысил лимит. Вся пачка отклонена — 0 частичных списаний!'
          : 'Leg 1 (Alice → Bob: 600) passed, but Leg 2 (Alice → Fee: 900) failed balance check. Entire linked batch aborted — zero partial debits!',
      });
    } else if (act === 'tx-crash-outbox') {
      ledger.outboxUnknown = true;
      ledger.log.unshift({
        tag: 'warn',
        code: 'SIGKILL → OUTBOX::UNKNOWN',
        text: isRu
          ? 'Процесс упал после TX 2 COMMIT и во время отправки вебхука! Балансы леджера в SQLite WAL целы, а DeliveryId помечен Unknown для идемпотентной сверки.'
          : 'Process crashed after TX 2 COMMIT mid-webhook! SQLite WAL ledger balances survived intact; DeliveryId is marked Unknown for idempotent reconciliation.',
      });
    }

    renderLedgerView();
  }

  function sourceLink(path: string): string {
    const docSlug = ARCH_DOC_ROUTES[path];
    if (docSlug) {
      return `<a class="arch-source-link" href="${docPrefix}${docSlug}"><span>${path}</span><span>→</span></a>`;
    }
    return `<a class="arch-source-link" href="${GITHUB_REPO}/blob/main/${path}" target="_blank" rel="noopener noreferrer"><span>${path}</span><span>↗</span></a>`;
  }

  function isoStageHtml(): string {
    const activeIds = activeLayer
      ? [activeLayer.id]
      : activeFlow
        ? [activeFlow.steps[step][0] === 'storage' ? 'cluster' : activeFlow.steps[step][0]]
        : [];
    return `<div class="arch-iso-stage">
      <div class="arch-iso-stack">
        ${layers
          .map((l) => {
            const marked = activeIds.includes(l.id);
            const muted = activeIds.length > 0 && !marked;
            return `<button type="button" class="arch-iso-plane arch-iso-plane--${l.id} ${marked ? 'is-marked' : ''} ${muted ? 'is-muted' : ''}" data-layer-jump="${l.id}" aria-label="${l.title}">
              <img src="${platesBase}${l.plate}" alt="${l.title}" />
            </button>`;
          })
          .join('')}
      </div>
      <div class="arch-iso-labels">
        ${layers
          .map((l) => {
            const marked = activeIds.includes(l.id);
            return `<a href="#layer/${l.id}" class="arch-iso-label ${marked ? 'is-marked' : ''}" data-layer="${l.id}">
              <span class="arch-iso-dot"></span>
              <span><strong>${l.num} · ${l.title}</strong><small>${l.sub}</small></span>
            </a>`;
          })
          .join('')}
      </div>
    </div>`;
  }

  function routesSvgHtml(): string {
    const [n0, s0, n1, s1, n2, s2, n3, s3, n4, s4] = ui.routeNodes;
    const activeId = activeLayer?.id ?? '';
    const node = (layerId: string, x: number, y: number, title: string, desc: string) => {
      const target = layerId === 'storage' ? 'cluster' : layerId;
      const marked = activeId === target;
      const muted = Boolean(activeId) && !marked;
      return `<g transform="translate(${x} ${y})" class="route-node ${marked ? 'is-marked' : ''} ${muted ? 'is-muted' : ''}" data-layer="${layerId}" data-layer-jump="${target}" role="button" tabindex="0">
        <rect x="-112" y="-48" width="224" height="96" rx="8"/>
        <text class="route-title" y="-4" text-anchor="middle">${title}</text>
        <text class="route-sub" y="22" text-anchor="middle">${desc}</text>
      </g>`;
    };
    return `<div class="arch-svg-wrap"><svg viewBox="0 0 800 540" aria-label="${ui.viewRoutes}">
      <defs><marker id="arr" markerWidth="7" markerHeight="7" refX="5" refY="3.5" orient="auto"><path d="M0 0L7 3.5 0 7Z" fill="#75777d"/></marker></defs>
      <g fill="none" stroke="#75777d" stroke-width="2" marker-end="url(#arr)">
        <path d="M400 128v82"/>
        <path d="M400 164H142v46"/>
        <path d="M400 164H658v46"/>
        <path d="M400 318v80"/>
        <path d="M142 318v44h218v36"/>
        <path d="M658 318v44H440v36"/>
      </g>
      ${node('channels', 400, 76, n0, s0)}
      ${node('runtime', 142, 266, n1, s1)}
      ${node('storage', 400, 266, n2, s2)}
      ${node('cluster', 658, 266, n3, s3)}
      ${node('core', 400, 456, n4, s4)}
    </svg></div>`;
  }

  function sequenceSvgHtml(flow: ArchFlow): string {
    const gap = 580 / Math.max(1, flow.actors.length - 1);
    const x = (i: number) => 120 + i * gap;
    const h = 128 + flow.arrows.length * 76;
    return `<div class="arch-svg-wrap"><svg viewBox="0 0 820 ${h}" aria-label="${flow.title}">
      ${flow.actors
        .map(
          (name, i) => `
          <line x1="${x(i)}" y1="64" x2="${x(i)}" y2="${h - 20}" stroke="var(--relega-line-strong)" stroke-dasharray="5 5" stroke-width="1.3"/>
          <rect x="${x(i) - 82}" y="12" width="164" height="44" rx="6" fill="var(--relega-chrome)" stroke="var(--relega-line-strong)" stroke-width="1.5"/>
          <text x="${x(i)}" y="39" text-anchor="middle" fill="var(--relega-text)" font-weight="700" font-size="14">${name}</text>`
        )
        .join('')}
      ${flow.arrows
        .map(([a, b, label], i) => {
          const y = 114 + i * 76;
          const isSelf = a === b;
          const sign = isSelf ? -1 : Math.sign(b - a);
          const x1 = x(a);
          const tipX = x(b);
          const tipY = isSelf ? y + 16 : y;
          const mid = isSelf ? x1 + 36 : (x1 + tipX) / 2;
          const layerId = flow.steps[i][0];
          return `<g class="seq-lane" data-step="${i}" data-layer="${layerId}" aria-current="${i === step ? 'step' : 'false'}" role="button" tabindex="0">
            <rect class="lane-bg" x="14" y="${y - 38}" width="792" height="62" rx="7"/>
            <circle cx="42" cy="${y - 7}" r="14" fill="${i === step ? '#cf4520' : 'var(--relega-surface)'}" stroke="var(--relega-line-strong)"/>
            <text x="42" y="${y - 2}" text-anchor="middle" font-family="var(--relega-font-mono)" font-size="12" font-weight="700" fill="${i === step ? '#fffaf4' : 'var(--relega-text)'}">${i + 1}</text>
            <path d="M${x1} ${y}${isSelf ? 'h72v16' : ''}H${tipX - sign * 8}" fill="none" stroke="var(--track, #cf4520)" stroke-width="2.4"/>
            <polygon points="${tipX},${tipY} ${tipX - sign * 12},${tipY - 6} ${tipX - sign * 12},${tipY + 6}" fill="var(--track, #cf4520)"/>
            <text x="${mid}" y="${y - 12}" text-anchor="middle" font-family="var(--relega-font-mono)" font-size="12.5" font-weight="700" fill="var(--relega-text)">${escapeHtml(label)}</text>
          </g>`;
        })
        .join('')}
    </svg></div>`;
  }

  function renderMapHome(): string {
    return `
      <h1>${ui.homeTitle}</h1>
      <p class="arch-lead">${formatRichText(ui.homeLead)}</p>
      <div class="arch-action-row">
        <a class="btn-primary" href="#ledger">${ui.ctaLedger} →</a>
        <a class="btn-limestone" href="#approaches">${ui.ctaApproaches}</a>
      </div>
      <h2>${ui.layersHeading}</h2>
      <div class="arch-list">
        ${layers
          .map(
            (l) => `<a class="arch-row" data-layer="${l.id}" href="#layer/${l.id}">
              <span class="arch-row-badge">${l.num}</span>
              <span class="arch-row-text"><strong>${l.title}</strong><small>${l.sub}</small></span>
              <span class="arch-row-arrow">→</span>
            </a>`
          )
          .join('')}
      </div>
    `;
  }

  function renderLayerNotes(layer: ArchLayer): string {
    return `
      <a class="arch-back" href="#map">← ${ui.backMap}</a>
      <h1>${layer.num} · ${layer.title}</h1>
      <p class="arch-lead">${formatRichText(layer.summary)}</p>
      <div class="arch-topics">
        ${layer.points
          .map(
            ([title, text, path], idx) => `<details ${idx === 0 ? 'open' : ''}>
              <summary><span>${formatRichText(title)}</span></summary>
              <p>${formatRichText(text)}</p>
              ${sourceLink(path)}
            </details>`
          )
          .join('')}
      </div>
      <h2>${ui.scenariosHeading}</h2>
      <div class="arch-list">
        ${layer.flows
          .map((fid) => {
            const f = byId(flows, fid);
            return f
              ? `<a class="arch-row" data-layer="${layer.id}" href="#flows/${f.id}">
                  <span class="arch-row-badge">→</span>
                  <span class="arch-row-text"><strong>${f.title}</strong><small>${ui.stepCount(f.steps.length)}</small></span>
                  <span class="arch-row-arrow">→</span>
                </a>`
              : '';
          })
          .join('')}
      </div>
      <h2>${ui.filesHeading}</h2>
      <div style="display:grid;gap:0.2rem">${layer.files.map(sourceLink).join('')}</div>
    `;
  }

  function renderApproachesView() {
    page!.className = '';
    page!.innerHTML = `<article class="arch-folio">
      <div class="arch-folio-head">
        <div>
          <h1>${ui.approachesTitle}</h1>
          <p class="arch-lead">${ui.approachesLead}</p>
          <div class="arch-action-row">
            <a class="btn-primary" href="#ledger">${ui.ctaLedger} →</a>
            <a class="btn-limestone" href="#flows">${ui.ctaFlows}</a>
          </div>
        </div>
        <figure class="arch-folio-plate">
          <img src="${platesBase}section-paxos-quorum.png" alt="${ui.approachesTitle}" />
        </figure>
      </div>
      <div class="approaches-stack">
        ${approaches
          .map(
            (a) => `<section class="approach-card" data-layer="${a.layer}">
              <div class="approach-head">
                <div class="approach-head-left">
                  <span class="approach-num">${a.num}</span>
                  <h2>${a.title}</h2>
                </div>
                <span class="approach-crate">${a.crate}</span>
              </div>
              <div class="approach-grid">
                <div class="approach-col approach-col--problem">
                  <span class="approach-col-label">${a.problemTitle}</span>
                  <p>${formatRichText(a.problem)}</p>
                </div>
                <div class="approach-col approach-col--solution">
                  <span class="approach-col-label">${a.solutionTitle}</span>
                  <p>${formatRichText(a.solution)}</p>
                </div>
              </div>
              <div class="approach-code relega-dark-shiki">${highlighted.approaches[a.id] ?? `<pre><code>${escapeHtml(a.code)}</code></pre>`}</div>
            </section>`
          )
          .join('')}
      </div>
    </article>`;
  }

  function renderLedgerView() {
    const isRu = locale === 'ru';
    const meta = byId(ledgerScenarios, ledger.scenario) ?? ledgerScenarios[0];
    const totals = sumLedger();
    const accts = Object.values(ledger.accounts);

    let buttonsHtml = '';
    if (ledger.scenario === 'transfer') {
      buttonsHtml = `
        <button type="button" class="btn-primary" data-ledger-act="tx-send-250">${isRu ? '1. Перевод Alice → Bob (250)' : '1. Transfer Alice → Bob (250)'}</button>
        <button type="button" class="btn-secondary" data-ledger-act="tx-replay-dup">${isRu ? '2. Повторить пакет (Duplicate)' : '2. Replay Packet (Duplicate)'}</button>
        <button type="button" class="btn-secondary" data-ledger-act="tx-replay-tamper">${isRu ? '3. Подменить сумму (Conflict)' : '3. Tamper Amount (Conflict)'}</button>
      `;
    } else if (ledger.scenario === 'twophase') {
      buttonsHtml = `
        <button type="button" class="btn-primary" data-ledger-act="tx-hold-400">${isRu ? '1. Зарезервировать холд (400)' : '1. Reserve Pending (400)'}</button>
        <button type="button" class="btn-secondary" data-ledger-act="tx-spend-700">${isRu ? 'Попытаться потратить 700' : 'Try Spend 700'}</button>
        <button type="button" class="btn-secondary" data-ledger-act="tx-post-hold">${isRu ? '2a. Подтвердить (Post)' : '2a. Post Pending'}</button>
        <button type="button" class="btn-secondary" data-ledger-act="tx-void-hold">${isRu ? '2b. Отменить (Void)' : '2b. Void Pending'}</button>
      `;
    } else {
      buttonsHtml = `
        <button type="button" class="btn-primary" data-ledger-act="tx-linked-ok">${isRu ? 'Провести связку (300 + 15 fee)' : 'Commit Linked Batch (300 + 15 fee)'}</button>
        <button type="button" class="btn-secondary" data-ledger-act="tx-linked-fail">${isRu ? 'Сломать Leg 2 (Атомарный откат)' : 'Fail Leg 2 (Atomic Rollback)'}</button>
        <button type="button" class="btn-secondary" data-ledger-act="tx-crash-outbox">${isRu ? 'SIGKILL перед Outbox Ack' : 'SIGKILL before Outbox Ack'}</button>
      `;
    }

    page!.className = '';
    page!.innerHTML = `<article class="arch-folio">
      <div class="arch-folio-head">
        <div>
          <h1>${ui.ledgerTitle}</h1>
          <p class="arch-lead">${formatRichText(ui.ledgerLead)}</p>
        </div>
        <figure class="arch-folio-plate">
          <img src="${platesBase}section-ledger-relay.png" alt="${ui.ledgerTitle}" />
        </figure>
      </div>

      <div class="ledger-scenarios-bar" role="group">
        ${ledgerScenarios
          .map(
            (sc) => `<button type="button" class="ledger-scen-btn" data-ledger-scen="${sc.id}" aria-pressed="${sc.id === ledger.scenario ? 'true' : 'false'}">${sc.label}</button>`
          )
          .join('')}
      </div>

      <div class="ledger-workbench">
        <div class="ledger-console">
          <div class="ledger-console-head">
            <div>
              <h2>${meta.title}</h2>
              <div style="font-family:var(--relega-font-mono);font-size:0.71rem;color:#9b9c95;margin-top:0.2rem">
                ${isRu ? 'Симуляция в браузере · синтетические тестовые счета' : 'In-browser simulation · synthetic demonstration accounts'}
              </div>
            </div>
            <span class="invariant-pill">${ui.ledgerInvariantOk} (${totals.debits})</span>
          </div>
          <p style="margin:0;font-size:0.9rem;color:#c2c1b8">${formatRichText(meta.desc)}</p>

          <div class="ledger-controls">
            ${buttonsHtml}
            <button type="button" class="btn-secondary" data-ledger-act="ledger-reset">${ui.ledgerReset}</button>
          </div>

          <table class="ledger-table">
            <thead>
              <tr>
                <th>${ui.ledgerColAccount}</th>
                <th class="num">${ui.ledgerColDebits}</th>
                <th class="num">${ui.ledgerColPending}</th>
                <th class="num">${ui.ledgerColCredits}</th>
                <th class="num">${ui.ledgerColAvail}</th>
              </tr>
            </thead>
            <tbody>
              ${accts
                .map(
                  (a) => `<tr>
                    <td><strong>${a.name}</strong> <span style="color:#7e818a">${a.id}</span></td>
                    <td class="num">${a.debitsPosted}</td>
                    <td class="num pending-val">${a.debitsPending || a.creditsPending ? `${a.debitsPending ? `-${a.debitsPending}` : `+${a.creditsPending}`}` : '0'}</td>
                    <td class="num">${a.creditsPosted}</td>
                    <td class="num avail-val">${a.id === 'acct#001' ? '—' : availOf(a)}</td>
                  </tr>`
                )
                .join('')}
            </tbody>
          </table>

          <div>
            <div style="font-family:var(--relega-font-mono);font-size:0.72rem;font-weight:700;color:#9b9c95;text-transform:uppercase;margin-bottom:0.45rem">
              ${ui.ledgerJournalHeading}
            </div>
            <div class="ledger-log">
              ${ledger.log
                .map(
                  (entry) => `<div class="ledger-log-entry">
                    <span class="log-tag log-tag--${entry.tag}">${entry.code}</span>
                    <span>${escapeHtml(entry.text)}</span>
                  </div>`
                )
                .join('')}
            </div>
          </div>
        </div>

        <div class="ledger-side-panel">
          <div class="ledger-code-box relega-dark-shiki">
            <div class="ledger-code-head">
              <span>${meta.codeTitle}</span>
              <span>relega-core · #![no_std]</span>
            </div>
            ${highlighted.ledgers[meta.id] ?? `<pre><code>${escapeHtml(meta.code)}</code></pre>`}
          </div>
        </div>
      </div>
    </article>`;
  }

  function renderFlowList(): string {
    return `
      <h1>${ui.flowsTitle}</h1>
      <p class="arch-lead">${ui.flowsLead}</p>
      <div class="arch-list">
        ${flows
          .map(
            (f, idx) => `<a class="arch-row" data-layer="${f.steps[0][0]}" href="#flows/${f.id}">
              <span class="arch-row-badge">0${idx + 1}</span>
              <span class="arch-row-text"><strong>${f.title}</strong><small>${f.summary} · ${ui.stepCount(f.steps.length)}</small></span>
              <span class="arch-row-arrow">→</span>
            </a>`
          )
          .join('')}
      </div>
    `;
  }

  function renderFlowStory(flow: ArchFlow): string {
    const [layerId, title, copy, signal] = flow.steps[step];
    const isLast = step === flow.steps.length - 1;
    return `
      <a class="arch-back" href="#flows">← ${ui.backFlows}</a>
      <h1>${flow.title}</h1>
      <div class="story-progress">
        <span>${layerId.toUpperCase()}</span>
        <span>${ui.stepOf(step + 1, flow.steps.length)}</span>
      </div>
      <div class="story-segments">
        ${flow.steps
          .map(
            (s, k) => `<button type="button" data-step="${k}" class="${k <= step ? 'passed' : ''}" aria-label="${s[1]}" title="${s[1]}"></button>`
          )
          .join('')}
      </div>
      <h2 style="margin-top:0.4rem">${formatRichText(title)}</h2>
      <p class="arch-lead" style="margin-bottom:0.65rem">${formatRichText(copy)}</p>
      <code class="story-signal">${escapeHtml(signal)}</code>
      <div class="story-controls">
        <button type="button" class="btn-limestone" data-action="prev" ${step === 0 ? 'disabled' : ''}>← ${ui.previousStep}</button>
        <button type="button" class="btn-limestone" data-action="autoplay">${autoplay ? ui.pause : ui.autoplay}</button>
        <button type="button" class="btn-primary" data-action="${isLast ? 'restart' : 'next'}">${isLast ? ui.restart : ui.next} →</button>
      </div>
    `;
  }

  function setAutoplay(on: boolean) {
    autoplay = on;
    clearTimeout(timer);
    if (on && activeFlow) {
      timer = setTimeout(() => selectStep(step + 1, true), 4500);
    }
  }

  function selectStep(next: number, play = false) {
    if (!activeFlow) return;
    const last = activeFlow.steps.length - 1;
    step = Math.max(0, Math.min(last, next));
    setAutoplay(play && step < last);
    history.replaceState(history.state, '', `#flows/${activeFlow.id}/${step + 1}`);
    syncLocaleHashLinks();
    renderWorkspace();
  }

  function renderWorkspace() {
    // Restore the same control and horizontal position after a diagram redraw.
    const focused = document.activeElement;
    const controls = activeFlow
      ? '.story-controls button, .story-segments button, .seq-lane'
      : '.stage-toolbar button, [data-layer-jump]';
    const focusIndex = Array.from(page!.querySelectorAll(controls)).findIndex((el) => el === focused);
    const scrollLeft = $('.arch-svg-wrap')?.scrollLeft;
    const readingHtml = activeLayer
      ? renderLayerNotes(activeLayer)
      : activeFlow
        ? renderFlowStory(activeFlow)
        : section === 'flows'
          ? renderFlowList()
          : renderMapHome();

    const showSequence = Boolean(activeFlow);
    const stageVisual = showSequence
      ? sequenceSvgHtml(activeFlow!)
      : mapView === 'routes'
        ? routesSvgHtml()
        : isoStageHtml();

    page!.className = 'arch-workspace';
    page!.innerHTML = `
      <article class="arch-reading">${readingHtml}</article>
      <section class="arch-stage">
        ${
          !showSequence
            ? `<div class="stage-toolbar">
                <button type="button" data-map-view="stack" aria-pressed="${mapView === 'stack'}">${ui.viewStack}</button>
                <button type="button" data-map-view="routes" aria-pressed="${mapView === 'routes'}">${ui.viewRoutes}</button>
              </div>`
            : ''
        }
        ${stageVisual}
        <div class="stage-hint">${showSequence ? ui.hintFlow : mapView === 'routes' ? ui.hintRoutes : ui.hintStack}</div>
      </section>
    `;
    const diagram = $('.arch-svg-wrap');
    if (diagram && diagram.scrollWidth > diagram.clientWidth) {
      const label = diagram.querySelector('.seq-lane[aria-current="step"] text:last-child');
      if (label) {
        const box = label.getBoundingClientRect();
        const center = box.left + box.width / 2 - diagram.getBoundingClientRect().left;
        diagram.scrollLeft = center - diagram.clientWidth / 2;
      } else {
        diagram.scrollLeft = scrollLeft ?? (diagram.scrollWidth - diagram.clientWidth) / 2;
      }
    }
    if (focusIndex >= 0) {
      const control = page!.querySelectorAll<HTMLElement | SVGElement>(controls)[focusIndex];
      const target = control?.matches(':disabled') ? $('.story-controls .btn-primary') : control;
      target?.focus({ preventScroll: true });
    }
  }

  function renderDiffView() {
    const isRu = locale === 'ru';
    const fx = ARCH_DIFF_FIXTURE;
    const v1Edges = new Set(fx.v1.crate_edges.map(([a, b]) => `${a}->${b}`));
    const v2Edges = new Set(fx.v2.crate_edges.map(([a, b]) => `${a}->${b}`));
    const allEdges = Array.from(new Set([...v1Edges, ...v2Edges]));
    const violationEdge = fx.expected_ci_diff.boundary_violation_path.join('->');

    const edgeRows = allEdges
      .map((edgeKey) => {
        const [from, to] = edgeKey.split('->');
        const inV1 = v1Edges.has(edgeKey);
        const inV2 = v2Edges.has(edgeKey);
        const isViolation = edgeKey === violationEdge;
        const badge = isViolation
          ? isRu
            ? 'НАРУШЕНИЕ ГРАНИЦЫ'
            : 'BOUNDARY VIOLATION'
          : !inV1 && inV2
            ? isRu
              ? '+ ДОБАВЛЕНО'
              : '+ ADDED'
            : inV1 && !inV2
              ? isRu
                ? '− УДАЛЕНО'
                : '− REMOVED'
              : isRu
                ? 'БЕЗ ИЗМЕНЕНИЙ'
                : 'UNCHANGED';
        const cls = isViolation
          ? 'diff-row is-violation'
          : !inV1 && inV2
            ? 'diff-row is-added'
            : inV1 && !inV2
              ? 'diff-row is-removed'
              : 'diff-row';
        return `<li class="${cls}"><code>${escapeHtml(from)} → ${escapeHtml(to)}</code><span class="diff-badge">${badge}</span></li>`;
      })
      .join('');

    const rulesHtml = `
      <ul class="diff-rules">
        <li>
          <strong>${isRu ? 'Доменные крейты' : 'Domain crates'}:</strong>
          <code>${escapeHtml(fx.policy.domain_crates.join(', '))}</code>
        </li>
        <li>
          <strong>${isRu ? 'Запрещённые зависимости домена' : 'Forbidden domain dependencies'}:</strong>
          <code>${escapeHtml(fx.policy.forbidden_domain_deps.join(', '))}</code>
        </li>
        <li>
          <strong>${isRu ? 'Топология хранения (v1 → v2)' : 'Execution topology (v1 → v2)'}:</strong>
          <code>${escapeHtml(fx.expected_ci_diff.topology_storage_change)}</code>
        </li>
      </ul>`;

    const violationsHtml = `
      <div class="diff-violation-box">
        <h4>${isRu ? '1. Нарушение границы домена (X05)' : '1. Domain Boundary Violation (X05)'}</h4>
        <p>${
          isRu
            ? `Крейт домена получил запрещённую зависимость по пути: `
            : `Domain crate introduced a forbidden dependency path: `
        }<code>${escapeHtml(fx.expected_ci_diff.boundary_violation_path.join(' → '))}</code></p>
        <h4>${isRu ? '2. Ломающее изменение контракта (X07)' : '2. Breaking Contract Change (X07)'}</h4>
        <p>${
          isRu
            ? `Владелец `
            : `Owner `
        }<code>${escapeHtml(fx.expected_ci_diff.breaking_contract_owner)}</code>: <code>${escapeHtml(
          fx.expected_ci_diff.breaking_kinds.join(', ')
        )}</code> (${
          isRu ? 'затронутые потребители' : 'affected consumers'
        }: <code>${escapeHtml(fx.expected_ci_diff.breaking_consumers.join(', '))}</code>)</p>
      </div>`;

    page!.className = 'arch-diff-page';
    page!.innerHTML = `
      <section class="arch-diff-shell">
        <header class="arch-diff-head">
          <p class="arch-stamp">${isRu ? 'CI-ПРОВЕРЯЕМЫЙ DIFF · X13' : 'CI-VERIFIED DIFF · X13'}</p>
          <h1>${escapeHtml(fx.title[locale])}</h1>
          <p class="arch-diff-source">${
            isRu
              ? 'Построено напрямую из того же JSON-файла, который проверяется в CI'
              : 'Rendered directly from the exact JSON fixture verified in CI'
          }: <code>${escapeHtml(fx.source_path)}</code></p>
        </header>
        <div class="arch-diff-grid">
          <article class="arch-diff-card">
            <h3>${escapeHtml(fx.v1.label)} → ${escapeHtml(fx.v2.label)}</h3>
            <ul class="diff-edges">${edgeRows}</ul>
          </article>
          <article class="arch-diff-card">
            <h3>${isRu ? 'Правила и место нарушения' : 'Rules & Violation Location'}</h3>
            ${rulesHtml}
            ${violationsHtml}
          </article>
        </div>
      </section>
    `;
  }

  function render() {
    setAutoplay(false);
    syncLocaleHashLinks();
    const [route, id, n] = location.hash.slice(1).split('/');
    section = nav.some(([k]) => k === route) ? route : route === 'layer' ? 'map' : 'map';
    activeLayer = route === 'layer' ? (byId(layers, id) ?? null) : null;
    activeFlow = route === 'flows' ? (byId(flows, id) ?? null) : null;
    step = activeFlow && activeFlow.steps[Number(n) - 1] ? Number(n) - 1 : 0;

    navEl!.innerHTML = nav
      .map(
        ([key, num, label, short]) =>
          `<a href="#${key}" ${key === section ? 'aria-current="page"' : ''}><span class="tab-idx">${num}</span><span class="full">${label}</span><span class="short">${short}</span></a>`
      )
      .join('');

    const title =
      activeLayer?.title ||
      activeFlow?.title ||
      nav.find(([k]) => k === section)?.[2] ||
      ui.homeTitle;
    document.title = `${title} · Relega`;

    if (section === 'approaches') {
      renderApproachesView();
    } else if (section === 'ledger') {
      renderLedgerView();
    } else if (section === 'diff') {
      renderDiffView();
    } else {
      renderWorkspace();
    }
    window.scrollTo(0, 0);
  }

  // Search index (zero checks!)
  const index = [
    ...layers.map((l) => [l.title, ui.searchTypes.layer, '#layer/' + l.id, l.sub + ' ' + l.summary]),
    ...approaches.map((a) => [a.title, ui.searchTypes.approach, '#approaches', a.problem + ' ' + a.solution + ' ' + a.crate]),
    ...ledgerScenarios.map((s) => [s.title, ui.searchTypes.ledger, '#ledger', s.desc]),
    ...flows.map((f) => [f.title, ui.searchTypes.flow, '#flows/' + f.id, f.summary + ' ' + f.steps.flat().join(' ')]),
  ];

  function runSearch() {
    const q = queryEl!.value.toLowerCase().trim();
    searchIndex = 0;
    searchItems = index
      .map(([title, type, url, extra]) => {
        const low = String(title).toLowerCase();
        const rank =
          low === q ? 0 : low.startsWith(q) ? 1 : low.includes(q) ? 2 : String(extra).toLowerCase().includes(q) ? 3 : 4;
        return { title, type, url, rank };
      })
      .filter((x) => x.rank < 4)
      .sort((a, b) => a.rank - b.rank)
      .slice(0, 10);
    hitsEl!.innerHTML = searchItems.length
      ? searchItems
          .map(
            (it, i) => `<a href="${it.url}" class="hit" aria-selected="${i === 0}"><span>${it.title}</span><small>${it.type}</small></a>`
          )
          .join('')
      : `<div class="no-results">${ui.searchEmpty}</div>`;
  }

  function showSearch() {
    queryEl!.value = '';
    runSearch();
    searchDialog!.showModal();
    queryEl!.focus();
  }

  function follow(hash: string) {
    if (location.hash === hash) render();
    else location.hash = hash;
  }

  function activateDiagram(el: HTMLElement | SVGElement) {
    if (el.dataset.layerJump) follow('#layer/' + el.dataset.layerJump);
    else if (el.dataset.step !== undefined) selectStep(Number(el.dataset.step));
  }

  document.addEventListener('click', (e) => {
    if (!(e.target instanceof Element)) return;
    const el = e.target.closest<HTMLElement | SVGElement>(
      '[data-action],[data-map-view],[data-layer-jump],[data-step],[data-ledger-scen],[data-ledger-act],a[href^="#"]'
    );
    if (!el) return;

    const act = el.dataset.action;
    if (act === 'close-search') {
      searchDialog.close();
      return;
    }
    if (act === 'prev' || act === 'next' || act === 'restart') {
      selectStep(act === 'restart' ? 0 : step + (act === 'next' ? 1 : -1));
      return;
    }
    if (act === 'autoplay' && activeFlow) {
      selectStep(step === activeFlow.steps.length - 1 ? 0 : step, !autoplay);
      return;
    }

    if (el.dataset.mapView === 'stack' || el.dataset.mapView === 'routes') {
      mapView = el.dataset.mapView;
      renderWorkspace();
      return;
    }

    if (el.dataset.layerJump || el.dataset.step !== undefined) {
      activateDiagram(el);
      return;
    }

    if (el.dataset.ledgerScen) {
      const sc = el.dataset.ledgerScen as 'transfer' | 'twophase' | 'linked';
      ledger = freshLedger(sc);
      renderLedgerView();
      return;
    }

    if (el.dataset.ledgerAct) {
      runLedgerAction(el.dataset.ledgerAct);
      return;
    }

    if (el instanceof HTMLAnchorElement && el.getAttribute('href')?.startsWith('#')) {
      e.preventDefault();
      if (searchDialog.open) searchDialog.close();
      follow(el.hash);
    }
  });

  document.addEventListener('keydown', (e) => {
    if (
      (e.key === 'Enter' || e.key === ' ') &&
      e.target instanceof SVGElement &&
      e.target.matches('.route-node, .seq-lane')
    ) {
      e.preventDefault();
      if (!e.repeat) activateDiagram(e.target);
      return;
    }
    if ((e.metaKey || e.ctrlKey) && e.key.toLowerCase() === 'k') {
      e.preventDefault();
      if (searchDialog.open) searchDialog.close();
      else showSearch();
    } else if (searchDialog.open && searchItems.length) {
      if (e.key === 'ArrowDown' || e.key === 'ArrowUp') {
        e.preventDefault();
        const children = hitsEl.children;
        children[searchIndex]?.setAttribute('aria-selected', 'false');
        searchIndex = (searchIndex + (e.key === 'ArrowDown' ? 1 : -1) + children.length) % children.length;
        children[searchIndex]?.setAttribute('aria-selected', 'true');
      } else if (e.key === 'Enter') {
        e.preventDefault();
        searchDialog.close();
        follow(searchItems[searchIndex].url);
      }
    }
  });

  searchDialog.addEventListener('click', (ev) => {
    if (ev.target === searchDialog) searchDialog.close();
  });
  $('#open-search')?.addEventListener('click', showSearch);
  queryEl.addEventListener('input', runSearch);
  document.querySelectorAll<HTMLElement>('[data-icon]').forEach((el) => {
    const name = el.getAttribute('data-icon');
    if (name) el.innerHTML = atlasIcon(name);
  });

  window.addEventListener('hashchange', render);
  render();
}
