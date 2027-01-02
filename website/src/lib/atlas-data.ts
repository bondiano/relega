import type { Locale } from './site';
import atlasDiffFixture from '../../../docs/architecture/fixtures/atlas-arch-diff-v1-v2.json';

export const ARCH_DIFF_FIXTURE = atlasDiffFixture;

export interface ArchLayer {
  id: 'channels' | 'runtime' | 'core' | 'cluster';
  num: string;
  title: string;
  sub: string;
  plate: string;
  summary: string;
  points: Array<[string, string, string]>;
  files: string[];
  flows: string[];
}

export interface ArchApproach {
  id: string;
  num: string;
  layer: 'channels' | 'runtime' | 'core' | 'storage' | 'cluster';
  title: string;
  crate: string;
  problemTitle: string;
  problem: string;
  solutionTitle: string;
  solution: string;
  code: string;
}

export interface ArchFlow {
  id: string;
  title: string;
  summary: string;
  actors: string[];
  arrows: Array<[number, number, string]>;
  steps: Array<['channels' | 'runtime' | 'core' | 'storage' | 'cluster', string, string, string]>;
}

export interface LedgerScenarioMeta {
  id: 'transfer' | 'twophase' | 'linked';
  label: string;
  title: string;
  desc: string;
  codeTitle: string;
  code: string;
}

export interface ArchLocaleBundle {
  metaTitle: string;
  metaDescription: string;
  nav: Array<[string, string, string, string]>;
  ui: {
    homeStamp: string;
    homeTitle: string;
    homeLead: string;
    ctaLedger: string;
    ctaApproaches: string;
    ctaFlows: string;
    layersHeading: string;
    backMap: string;
    backFlows: string;
    scenariosHeading: string;
    filesHeading: string;
    viewStack: string;
    viewRoutes: string;
    hintStack: string;
    hintRoutes: string;
    hintFlow: string;
    approachesStamp: string;
    approachesTitle: string;
    approachesLead: string;
    ledgerStamp: string;
    ledgerTitle: string;
    ledgerLead: string;
    ledgerInvariantOk: string;
    ledgerColAccount: string;
    ledgerColDebits: string;
    ledgerColPending: string;
    ledgerColCredits: string;
    ledgerColAvail: string;
    ledgerJournalHeading: string;
    ledgerReset: string;
    flowsStamp: string;
    flowsTitle: string;
    flowsLead: string;
    stepOf: (step: number, total: number) => string;
    stepCount: (n: number) => string;
    previousStep: string;
    pause: string;
    autoplay: string;
    restart: string;
    next: string;
    searchPlaceholder: string;
    searchEmpty: string;
    searchTypes: {
      layer: string;
      approach: string;
      ledger: string;
      flow: string;
    };
    routeNodes: [string, string, string, string, string, string, string, string, string, string];
  };
  layers: ArchLayer[];
  approaches: ArchApproach[];
  ledgerScenarios: LedgerScenarioMeta[];
  flows: ArchFlow[];
}

export const ARCH_DOC_ROUTES: Record<string, string> = {
  'docs/architecture.md': 'architecture/',
  'docs/messaging.md': 'messaging/',
  'docs/storage.md': 'storage/',
  'docs/cluster.md': 'cluster/',
  'docs/diagrams/README.md': 'diagrams/',
  'docs/dx.md': 'dx/',
  'docs/discord-guide.md': 'discord-guide/',
  'docs/omni-channel.md': 'omni-channel/',
  'docs/agents.md': 'agents/',
  'docs/mcp.md': 'mcp/',
  'docs/otel.md': 'otel/',
  'docs/bot-api-10.5.md': 'bot-api-10.5/',
  'docs/esp32.md': 'esp32/',
};

const CODE_TRANSFER = `use relega::domain::Aggregate;
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq)]
struct Transfer { id: u128, amount: u64 }

#[derive(Clone, Default)]
struct Ledger {
    debit: u64,
    credit: u64,
    receipts: BTreeMap<u128, Transfer>,
}

enum Refusal { Duplicate, Conflict, ExceedsCredits, Overflow }

impl Aggregate for Ledger {
    type Command = Transfer;
    type Event = Transfer;
    type Rejection = Refusal;

    fn decide(&self, cmd: &Transfer) -> Result<Transfer, Refusal> {
        if let Some(prev) = self.receipts.get(&cmd.id) {
            return Err(if prev == cmd { Refusal::Duplicate } else { Refusal::Conflict });
        }
        self.debit.checked_sub(cmd.amount).ok_or(Refusal::ExceedsCredits)?;
        self.credit.checked_add(cmd.amount).ok_or(Refusal::Overflow)?;
        Ok(*cmd)
    }

    fn evolve(&self, event: &Transfer) -> Self {
        let mut next = self.clone();
        next.debit -= event.amount;
        next.credit += event.amount;
        next.receipts.insert(event.id, *event);
        next
    }
}`;

const CODE_TWOPHASE = `use relega::domain::Aggregate;

#[derive(Clone, Copy)]
struct Balance { available: u64, pending: Option<(u128, u64)> }
#[derive(Clone, Copy)]
enum Cmd { Reserve(u128, u64), Post(u128), Void(u128) }
enum Refusal { ExceedsCredits, AlreadyHeld, NotFound }

impl Aggregate for Balance {
    type Command = Cmd;
    type Event = Balance;
    type Rejection = Refusal;

    fn decide(&self, cmd: &Cmd) -> Result<Balance, Refusal> {
        match (*cmd, self.pending) {
            (Cmd::Reserve(id, amount), None) => Ok(Balance {
                available: self.available.checked_sub(amount)
                    .ok_or(Refusal::ExceedsCredits)?,
                pending: Some((id, amount)),
            }),
            (Cmd::Reserve(..), Some(_)) => Err(Refusal::AlreadyHeld),
            (Cmd::Post(id), Some((key, _))) if id == key =>
                Ok(Balance { pending: None, ..*self }),
            (Cmd::Void(id), Some((key, amount))) if id == key =>
                Ok(Balance { available: self.available + amount, pending: None }),
            _ => Err(Refusal::NotFound),
        }
    }

    fn evolve(&self, event: &Balance) -> Self { *event }
}`;

const CODE_LINKED = `use relega::domain::Aggregate;

// Stage every step on a copy. A refusal discards the entire batch.
fn decide_linked_batch<A: Aggregate + Clone>(
    ledger: &A,
    batch: &[A::Command],
) -> Result<(A, Vec<A::Event>), A::Rejection> {
    let mut staged = ledger.clone();
    let mut events = Vec::with_capacity(batch.len());
    for cmd in batch {
        let event = staged.decide(cmd)?;
        staged = staged.evolve(&event);
        events.push(event);
    }
    Ok((staged, events))
}
// The host must commit state, receipt and outbox together.
// Reconcile unknown delivery before retrying an external effect.`;

export const ARCH_DATA: Record<Locale, ArchLocaleBundle> = {
  ru: {
    metaTitle: 'Архитектура — Relega',
    metaDescription:
      'Интерактивный разбор архитектуры Relega: 4 слоя системы, инженерные подходы (FIFO, Sans-I/O, Outbox, Fencing), транзакционные акторы двойной записи и прикладные сценарии.',
    nav: [
      ['map', '01', 'Карта слоёв', 'Карта'],
      ['approaches', '02', 'Подходы и инварианты', 'Подходы'],
      ['ledger', '03', 'Транзакционные акторы', 'Транзакции'],
      ['flows', '04', 'Прикладные сценарии', 'Сценарии'],
      ['diff', '05', 'Разница архитектур', 'Diff'],
    ],
    ui: {
      homeStamp: 'ИНЖЕНЕРНЫЙ РАЗБОР · RELEGA CORE',
      homeTitle: 'Архитектура Relega',
      homeLead:
        'Как одно `#![no_std]`-ядро разделяет чистые доменные решения (`decide → evolve`), владение состоянием (FIFO / SQLite / Paxos) и канальный I/O — для транзакционных систем, Telegram/LLM и Discord.',
      ctaLedger: 'Стенд транзакций',
      ctaApproaches: 'Подходы и инварианты',
      ctaFlows: 'Прикладные сценарии',
      layersHeading: 'Четыре слоя системы',
      backMap: 'К карте слоёв',
      backFlows: 'Все сценарии',
      scenariosHeading: 'Связанные сценарии',
      filesHeading: 'Исходники и главы документации',
      viewStack: '4 слоя (изометрия)',
      viewRoutes: 'Граф маршрутов',
      hintStack: 'Нажмите на любой слой схемы для разбора границ',
      hintRoutes: 'Три хоста владения исполняют один и тот же Program',
      hintFlow: 'Нажимайте шаги прямо на схеме последовательности',
      approachesStamp: 'РАЗБОР ИНЖЕНЕРНЫХ ПОДХОДОВ',
      approachesTitle: 'Почему Relega устроена именно так',
      approachesLead:
        'Вместо общих лозунгов — пять конкретных архитектурных границ: что ломается в наивной async-реализации и какой механизм Relega закрывает проблему на уровне типов или протокола.',
      ledgerStamp: 'ИНТЕРАКТИВНЫЙ СТЕНД · ДВОЙНАЯ ЗАПИСЬ',
      ledgerTitle: 'Транзакционные акторы и двойная запись',
      ledgerLead:
        'Живой актор финансового леджера поверх Relega `Aggregate`: строгая сериализация по ключу, двойная запись (`Σ Дебеты = Σ Кредиты`), 128-битная идемпотентность, двухфазные холды и атомарные связки.',
      ledgerInvariantOk: 'ИНВАРИАНТ OK · Σ ДЕБЕТ = Σ КРЕДИТ',
      ledgerColAccount: 'Счёт (Actor Key)',
      ledgerColDebits: 'Debits Posted',
      ledgerColPending: 'Pending Hold',
      ledgerColCredits: 'Credits Posted',
      ledgerColAvail: 'Доступно',
      ledgerJournalHeading: 'Неизменяемый журнал переводов и квитанций (WAL / Receipts)',
      ledgerReset: 'Сбросить стенд',
      flowsStamp: 'ПРИКЛАДНЫЕ И КЛАСТЕРНЫЕ СЦЕНАРИИ',
      flowsTitle: 'Трассировка реальных сценариев',
      flowsLead:
        'Пошагово проследите, как событие проходит через адаптер, FIFO-очередь, ядро, журнал и восстановление после сбоя — для Telegram/LLM, Discord, омниканальности, SQLite WAL, Paxos и ESP32.',
      stepOf: (s, total) => `Шаг ${s} из ${total}`,
      stepCount: (n) => `${n} шагов`,
      previousStep: 'Назад',
      pause: 'Пауза',
      autoplay: 'Авто',
      restart: 'Сначала',
      next: 'Далее',
      searchPlaceholder: 'Слой, подход, транзакция или сценарий…',
      searchEmpty: 'Ничего не найдено. Попробуйте «FIFO», «Paxos», «outbox» или «двойная запись».',
      searchTypes: {
        layer: 'Слой',
        approach: 'Подход',
        ledger: 'Транзакции',
        flow: 'Сценарий',
      },
      routeNodes: [
        'Адаптер канала',
        'Событие и ключ',
        'Tokio Registry',
        'FIFO-очередь в RAM',
        'DurableHost',
        'SQLite / Postgres WAL',
        'Paxos Cluster',
        'Реплицируемый лог',
        'Ядро Program',
        'decide → evolve',
      ],
    },
    layers: [
      {
        id: 'channels',
        num: '01',
        title: 'Каналы и адаптеры',
        sub: 'Telegram · Discord · Omni · Web · ESP32',
        plate: 'hero-layers/layer-1-channels.png',
        summary:
          'Адаптер переводит внешний протокол в типизированное событие и извлекает ключ актора, не смешивая сетевой транспорт с состоянием домена.',
        points: [
          [
            'Telegram и LLM-стриминг',
            'Извлекает ключ `(chat_id, sender_id)`. Поддерживает нативный `sendMessageDraft` через `DraftRegistry` для стриминга ответов LLM и подтверждает polling offset только после приёма.',
            'docs/bot-api-10.5.md',
          ],
          [
            'Нативный Discord-клиент',
            '552 сгенерированные модели OpenAPI, шардинг Gateway, Components V2, авто-defer до 3 секунд и доказательство прав `require_perm` без сторонних обёрток.',
            'docs/discord-guide.md',
          ],
          [
            'Омниканальные сессии (`relega-omni`)',
            'Нормализует Telegram, Discord и WebSockets в один `OmniEvent`. Одноразовый код `/link <code>` связывает разные каналы с одним живым актором.',
            'docs/omni-channel.md',
          ],
          [
            'Встраиваемые устройства и MQTT 5',
            'На ESP32 прошивка передаёт команды напрямую в `Aggregate` без HTTP и Telegram-типов, подтверждая коммит через `WireFrame::Ack`.',
            'docs/esp32.md',
          ],
        ],
        files: ['docs/bot-api-10.5.md', 'docs/discord-guide.md', 'docs/omni-channel.md', 'docs/esp32.md'],
        flows: ['telegram-llm', 'discord', 'omni', 'esp32'],
      },
      {
        id: 'runtime',
        num: '02',
        title: 'Рантайм и очереди FIFO',
        sub: 'relega-tokio · Registry · Supervision',
        plate: 'hero-layers/layer-2-runtime.png',
        summary:
          'Управляет жизненным циклом акторов в процессе: ровно один владелец и ограниченная FIFO-очередь на каждый ключ исключают гонки и блокировки чужих пользователей.',
        points: [
          [
            'Изоляция по ключу (Per-Key Mailbox)',
            'Повторный клик пользователя или второй запрос по тому же счёту встают строго в хвост очереди того же актора — параллельная мутация невозможна.',
            'crates/tokio/README.md',
          ],
          [
            'Ограниченное обратное давление (Backpressure)',
            'Переполнение очереди конкретного ключа возвращает контролируемый отказ, не обрушивая память всего сервиса и не тормозя другие ключи.',
            'docs/architecture.md',
          ],
          [
            'Изоляция паник и плавный drain',
            'Паника в одном обработчике не роняет диспетчер. При `SIGTERM` раннер прекращает приём новых апдейтов и аккуратно дорабатывает принятые ходы.',
            'docs/operations.md',
          ],
          [
            'Надёжные AI-агенты, MCP и OpenTelemetry',
            'Журналируемый цикл ReAct (`StepJournal`), HITL-подтверждения с `Grant<ToolApproved>`, fail-closed MCP (`rmcp`) и сквозной W3C `traceparent` (`relega-otel`).',
            'docs/agents.md',
          ],
        ],
        files: ['docs/architecture.md', 'crates/tokio/README.md', 'docs/agents.md', 'docs/mcp.md', 'docs/otel.md'],
        flows: ['telegram-llm', 'discord', 'durable-agent-hitl', 'durable-crash'],
      },
      {
        id: 'core',
        num: '03',
        title: 'Ядро #![no_std] и DSL',
        sub: 'relega-core · Aggregate · Grant<T> · DialogForm',
        plate: 'hero-layers/layer-3-core.png',
        summary:
          'Чистое ядро без зависимости от Tokio, HTTP и баз данных. Содержит модель актора, чистый `Aggregate` (`decide → evolve`), статический DI и compile-time доказательства прав.',
        points: [
          [
            'Чистые агрегаты `decide → evolve`',
            '`decide(&state, &cmd)` валидирует инварианты без I/O и возвращает факт или бизнес-отказ; `evolve(&mut state, &event)` детерминированно применяет факт.',
            'crates/core/src/domain.rs',
          ],
          [
            'Static DI (`Res<T>`) и права (`Grant<T>`)',
            'Отсутствующая зависимость не собирается в `cargo build`. `Grant<T>` помечен `!Sync + !Clone`, чтобы доказательство прав нельзя было сохранить в сессию.',
            'docs/dependency-injection.md',
          ],
          [
            'Живые диалоги и защита `@rev`',
            '`DialogForm` и `dialog!` компилируют многошаговые экраны с проверкой длины callback ≤64 байт и отсечкой устаревших нажатий по номеру ревизии.',
            'docs/dialogs.md',
          ],
        ],
        files: ['crates/core/src/lib.rs', 'crates/core/src/domain.rs', 'docs/architecture.md'],
        flows: ['telegram-llm', 'omni', 'esp32'],
      },
      {
        id: 'cluster',
        num: '04',
        title: 'Хранилище и Paxos-кластер',
        sub: 'SQLite WAL · PostgreSQL · relega-cluster · mTLS',
        plate: 'hero-layers/layer-4-cluster.png',
        summary:
          'Отвечает за то, что переживёт падение процесса и разрыв сети: двутранзакционный `DurableHost` с outbox и zero-dep Sans-I/O Multi-Slot Paxos.',
        points: [
          [
            'Двутранзакционный `DurableHost`',
            'SQLite WAL (`synchronous=FULL`) и PostgreSQL фиксируют состояние, квитанцию и отложенные outbox-эффекты в одной ACID-транзакции.',
            'docs/storage.md',
          ],
          [
            'Sans-I/O Multi-Slot Paxos (`relega-cluster`)',
            '`Replica::step(&mut self, Event) -> Vec<Action>` не трогает часы, сокеты и диски. Зависимости крейта — пустое множество (проверено `cargo relega graph`).',
            'docs/cluster.md',
          ],
          [
            'Epoch Fencing и Joint Consensus',
            'При передаче владения (`Drain → Activate` или `Recover`) эпоха растёт: запоздавший `Finish` от старого воркера получает `Rejected(Stale)`.',
            'docs/cluster.md',
          ],
          [
            'Формальная верификация TLA+ / TLC',
            'Протоколы консенсуса, передачи владения и компакции специфицированы в `specs/tla/` (0 нарушений на >105M состояний) и проверены 256-seed DST.',
            'docs/diagrams/README.md',
          ],
        ],
        files: ['docs/storage.md', 'docs/cluster.md', 'docs/messaging.md'],
        flows: ['durable-crash', 'paxos-handoff'],
      },
    ],
    approaches: [
      {
        id: 'fifo-vs-locks',
        num: '01',
        layer: 'runtime',
        title: 'Per-Key FIFO-актор вместо общих мьютексов и гонок',
        crate: 'relega-tokio::Registry',
        problemTitle: 'Наивный подход (async-обработчики + общий пул)',
        problem:
          'Два быстрых нажатия кнопки оплаты или два сообщения в один чат исполняются параллельно. Два хендлера читают один и тот же баланс, оба проходят проверку и списывают деньги дважды, а ручные `Mutex<HashMap>` создают дедлоки и блокируют весь процесс.',
        solutionTitle: 'Подход Relega (один актор и FIFO-очередь на ключ)',
        solution:
          '`Registry` назначает каждому ключу (счёт, чат, комната) единственного владельца с ограниченной FIFO-очередью. Второй запрос того же пользователя ждёт завершения первого хода, но соседние тысячи пользователей обрабатываются полностью параллельно без общих блокировок.',
        code: `// Ключ определяет границу сериализации: по счёту, по чату или по связке каналов
let registry = Registry::keyed(program, Account::default, |ev: &TransferEvent| {\n    Some(ev.debit_account_id)\n})
    .mailbox_capacity(64);`,
      },
      {
        id: 'sans-io',
        num: '02',
        layer: 'core',
        title: 'Чистый decide → evolve и Sans-I/O ядро протокола',
        crate: 'relega-core · relega-cluster',
        problemTitle: 'Наивный подход (логика перемешана с SQL и HTTP)',
        problem:
          'Бизнес-правила вызывают `reqwest` и `sqlx` прямо внутри обработчика. Протестировать редкую гонку или сбой сети невозможно без Docker и нестабильных моков, а код нельзя перенести с сервера на embedded.',
        solutionTitle: 'Подход Relega (синхронный шаг -> список действий)',
        solution:
          'И бизнес-агрегат (`Aggregate::decide/evolve`), и весь кластерный консенсус (`Replica::step(&mut self, Event) -> Vec<Action>`) не знают о времени, сокетах и дисках. Один и тот же код работает на сервере, в ESP32 `#![no_std]` и в детерминированном симуляторе `sim::Network`.',
        code: `// Никаких async/Tokio/сокетов внутри ядра консенсуса:
let actions: Vec<Action> = replica.step(Event::Received { from: peer, message: msg });
// Драйвер (Tokio TCP+mTLS или sim::Network) сам исполняет Persist / Send / Schedule`,
      },
      {
        id: 'two-tx-outbox',
        num: '03',
        layer: 'storage',
        title: 'Двутранзакционный ход и честная граница Outbox Unknown',
        crate: 'relega-storage · relega-sqlite · relega-postgres',
        problemTitle: 'Наивный подход (HTTP-запрос внутри транзакции БД)',
        problem:
          'Если вызвать внешний API внутри SQL-транзакции и процесс упадёт до `COMMIT`, платёж ушёл во внешний мир, а база откатилась. Если сначала `COMMIT`, а потом HTTP и процесс упал — эффект потерян навсегда.',
        solutionTitle: 'Подход Relega (ACID Outbox + явный статус Unknown)',
        solution:
          '`TX 1` принимает вход; чистый обработчик вычисляет новое состояние и отложенные эффекты; `TX 2` атомарно сохраняет `(state + receipt + outbox)` с `fsync`. Внешний диспетчер отправляет эффект после коммита; при обрыве связи с неидемпотентным API запись честно помечается `Unknown` до сверки.',
        code: `// TX 2 (SQLite WAL synchronous=FULL / PostgreSQL) фиксирует всё целиком:
// [new_state, receipt(cmd_id), inbox_cursor, outbox_intents[]] -> COMMIT
// Только после fsync OutboxDispatcher отправляет внешний вызов с DeliveryId.`,
      },
      {
        id: 'epoch-fencing',
        num: '04',
        layer: 'cluster',
        title: 'Epoch Fencing и живая передача владения без split-brain',
        crate: 'relega-cluster · relega-cluster-net',
        problemTitle: 'Наивный подход (таймаут heartbeat = перехват владения)',
        problem:
          'Узел A «завис» на GC или потерял сеть на 5 секунд. Узел B решил, что A мёртв, и начал обрабатывать запросы счёта. Затем узел A «проснулся» и записал устаревший результат поверх новых данных.',
        solutionTitle: 'Подход Relega (монотонные эпохи и кворумный Recover)',
        solution:
          'Доступность по SWIM/HRW никогда не даёт права на запись. Только кворумная запись `Claim`/`Recover` в Paxos-логе выдаёт новому воркеру более высокую эпоху (`epoch + 1`). Любой запоздавший `Finish` старого зомби-воркера детерминированно отвергается как `Rejected(Stale)`.',
        code: `// Плановый переезд:   Drain(epoch=4) -> Activate(worker=B, epoch=5)
// Аварийный перехват: Recover(worker=B, epoch=5)
// Запоздалый Finish от A(epoch=4) -> Outcome::Rejected(StaleEpoch)`,
      },
      {
        id: 'compile-time',
        num: '05',
        layer: 'channels',
        title: 'Инварианты на этапе компиляции вместо паник в проде',
        crate: 'relega-macros · relega-core',
        problemTitle: 'Наивный подход (строковые роуты и динамический DI)',
        problem:
          'Callback превышает лимит 64 байта Telegram, зависимость забыли положить в контейнер, или обработчик администратора забыл проверить роль — всё это успешно компилируется и падает у пользователя.',
        solutionTitle: 'Подход Relega (Grant<T>, Res<T>, const-проверки)',
        solution:
          '`CallbackData` считает максимальную длину в байтах на `const`-этапе, `Res<T>` проверяет `Provides<T>` на `AppDeps` во время `cargo build`, а `Grant<IsAdmin>` (`!Sync + !Clone`) физически не позволяет вызвать админ-хендлер без прохождения `authorize`-гейта.',
        code: `async fn refund(
    order: Callback<OrderAction>,
    _admin: Grant<IsAdmin>,               // !Sync + !Clone proof token
    ledger: Res<LedgerStore>,             // checked against AppDeps at build time
) -> BotResult {\n    ledger.refund(order.data).await?;\n    Ok(Change::Handled)\n}`,
      },
    ],
    ledgerScenarios: [
      {
        id: 'transfer',
        label: '01 · Двойная запись и идемпотентность',
        title: 'Атомарный перевод + защита от дублей и подмены',
        desc: 'Каждая операция несёт 128-битный `TransferId`. Попробуйте провести перевод, затем повторить тот же сетевой пакет (`Duplicate`) и отправить тот же ID с изменённой суммой (`Conflict`).',
        codeTitle: 'double_entry_actor.rs',
        code: CODE_TRANSFER,
      },
      {
        id: 'twophase',
        label: '02 · Двухфазный холд (Reserve → Post / Void)',
        title: 'Двухфазное резервирование средств (Pending Escrow)',
        desc: 'Шаг 1 блокирует `400` в `debits_pending` (доступный баланс падает мгновенно — повторная трата получит `ExceedsCredits`). Шаг 2 атомарно подтверждает списание (`Post`) или снимает холд (`Void`).',
        codeTitle: 'two_phase_hold.rs',
        code: CODE_TWOPHASE,
      },
      {
        id: 'linked',
        label: '03 · Связанная пачка + краш перед Outbox',
        title: 'Linked Events (all-or-nothing) и граница Unknown при сбое',
        desc: 'Связка «Платёж `300` + Комиссия `15`» откатывается целиком при нехватке даже `1` единицы. Симуляция сбоя ОС показывает, как SQLite WAL сохраняет перевод, помечая внешний вебхук как `Unknown`.',
        codeTitle: 'linked_batch_outbox.rs',
        code: CODE_LINKED,
      },
    ],
    flows: [
      {
        id: 'telegram-llm',
        title: 'Telegram: стриминг LLM через FIFO-актор',
        summary: 'Как потоковый ответ языковой модели не конфликтует с новыми сообщениями пользователя.',
        actors: ['Telegram', 'Adapter', 'FIFO Actor', 'LLM + Draft'],
        arrows: [
          [0, 1, 'Update #812 (Text)'],
          [1, 2, 'enqueue(chat, user)'],
          [2, 3, 'stream_draft(tokens)'],
          [3, 0, 'sendMessageDraft × N'],
          [2, 1, 'Change::Set(history)'],
        ],
        steps: [
          ['channels', 'Приём Update из Telegram', 'Адаптер извлекает ключ `(chat_id, user_id)` и проверяет, что апдейт не дубликат по offset.', 'Update { id: 812, key: (chat, user) }'],
          ['runtime', 'Постановка в FIFO-очередь ключа', 'Пока текущий ход LLM не завершится, второе сообщение того же пользователя ждёт в очереди без гонки состояния.', 'Mailbox::push(key) -> Ticket(#812)'],
          ['core', 'Запуск обработчика с `Res<LlmClient>`', 'Компилятор гарантировал наличие `LlmClient` в `AppDeps`. История диалога передаётся по мутабельному владению `State<ChatMem>`.', 'ask(Text, Res<LlmClient>, State<ChatMem>)'],
          ['channels', 'Нативный стриминг черновика', '`DraftRegistry` троттлит обновления и отправляет живые чанки через `sendMessageDraft`, а в конце фиксирует итоговое сообщение.', 'DraftRegistry::flush -> sendMessageDraft'],
          ['core', 'Атомарное обновление памяти сессии', 'Только после завершения хода актор применяет `Change::Set(new_history)` и берёт следующее сообщение из очереди.', 'Ok(Change::Set(history))'],
        ],
      },
      {
        id: 'discord',
        title: 'Discord: Components V2 и авто-defer',
        summary: 'Обработка slash-команды с гарантированным ответом до 3-секундного дедлайна Discord.',
        actors: ['Discord GW', 'DiscordRouter', 'Watchdog', 'Handler'],
        arrows: [
          [0, 1, 'INTERACTION_CREATE'],
          [1, 2, 'arm auto_defer(2.2s)'],
          [1, 3, 'require_perm(MANAGE_GUILD)'],
          [3, 0, 'reply_v2(ui! { container })'],
        ],
        steps: [
          ['channels', 'Событие Gateway / Ed25519 Webhook', 'Нативный `relega-discord-types` парсит команду `/deploy` без сторонних обёрток.', 'Interaction::ApplicationCommand(OpsCmd::Deploy)'],
          ['runtime', 'Страховка дедлайна 3 секунды', 'Таймер `auto_defer(2_200ms)` автоматически отправит `DeferredChannelMessage`, если внешняя БД задерживается.', 'Watchdog::arm(Duration::from_millis(2200))'],
          ['core', 'Проверка прав и выдача `Grant`', 'Кеш ролей вычисляет права гильдии; `ctx.require_perm` возвращает доказательство, без которого операция не выполняется.', 'let _grant = ctx.require_perm(MANAGE_GUILD)?'],
          ['channels', 'Рендер Components V2 через `ui!`', 'Макрос `ui!` собирает типизированный контейнер с кнопками Ship / Cancel и отправляет эфемерный ответ.', 'ctx.reply_v2(panel, ephemeral: true)'],
        ],
      },
      {
        id: 'omni',
        title: 'Омниканальность: один актор на Telegram + Discord + Web',
        summary: 'Привязка аккаунтов через одноразовый код /link <code> с общей живой сессией.',
        actors: ['Telegram', 'Discord', 'OmniRouter', 'Shared Actor'],
        arrows: [
          [0, 2, '/link 849-201'],
          [2, 3, 'bind(TG, LinkedAccount#7)'],
          [1, 2, 'click "Escalate P1"'],
          [2, 3, 'same OmniKey::LinkedAccount(7)'],
          [3, 0, 'sync screen update'],
        ],
        steps: [
          ['channels', 'Запрос привязки в Telegram', 'Пользователь вводит одноразовый код, выданный веб-порталом или Discord-ботом.', 'OmniCommand::Link { code: "849-201" }'],
          ['storage', 'Атомарное связывание ключа', 'SQLite-таблица связей переводит оба канала на единый адрес OmniKey::LinkedAccount(7).', 'LinkStore::commit(tg_id -> account_7)'],
          ['channels', 'Клик в Discord по той же заявке', 'Нажатие кнопки Escalate P1 в Discord нормализуется в тот же OmniEvent.', 'OmniEvent::Action("esc") from Discord'],
          ['core', 'Один OmniActor обрабатывает событие', 'Актор читает единое состояние тикета и обновляет приоритет без дублирования бизнес-логики.', 'OmniActor::on_event(&mut state, ev)'],
          ['channels', 'Рендер под возможности каждого канала', 'ChannelOptions применяет ephemeral в Discord, disable_notification в Telegram и JSON-событие в Web.', 'OmniScreen::render(ChannelOptions)'],
        ],
      },
      {
        id: 'durable-crash',
        title: 'SQLite WAL: падение процесса между коммитом и HTTP',
        summary: 'Как двутранзакционный DurableHost переживает SIGKILL без двойного списания.',
        actors: ['Ingress', 'SQLite WAL', 'Actor Core', 'Outbox'],
        arrows: [
          [0, 1, 'TX 1: admit(cmd_id=41)'],
          [1, 2, 'load state + decide/evolve'],
          [2, 1, 'TX 2: COMMIT state + outbox'],
          [1, 3, 'dispatch -> SIGKILL mid-HTTP!'],
          [3, 1, 'reboot -> status = Unknown'],
        ],
        steps: [
          ['storage', 'TX 1: фиксация входящей команды', 'Команда записывается в журнал приёма с fsync до подтверждения клиенту (HTTP 200 / offset).', 'BEGIN IMMEDIATE -> INSERT inbox(cmd_id=41) -> COMMIT'],
          ['core', 'Чистое вычисление хода', 'Aggregate::decide → evolve вычисляет новое состояние и отложенный Outbox-интент без сетевых вызовов.', 'Outcome::Commit { state, effects: [Notify] }'],
          ['storage', 'TX 2: единый атомарный коммит', 'Новое состояние, квитанция cmd_id=41 и запись outbox фиксируются одной транзакцией (PRAGMA synchronous=FULL).', 'COMMIT (state_v2 + receipt_41 + outbox_1)'],
          ['cluster', 'Обрыв связи / SIGKILL во время отправки', 'Процесс успел записать pre-send claim, отправил HTTP-пакет и упал до получения ответа.', 'PreSendClaim(DeliveryId) -> CRASH'],
          ['storage', 'Честное восстановление после рестарта', 'Повтор cmd_id=41 вернёт Duplicate (состояние не искажено). Неподтверждённый эффект получает статус Unknown до идемпотентной сверки.', 'Recovery -> Outbox::Unknown (reconcile required)'],
        ],
      },
      {
        id: 'paxos-handoff',
        title: 'Paxos-кластер: передача владения и отсечка зомби-воркера',
        summary: 'Как epoch fencing гарантирует ровно одного активного писателя при сетевом лаге.',
        actors: ['Worker A (e=4)', 'Paxos Quorum', 'Worker B (e=5)'],
        arrows: [
          [0, 1, 'lag / heartbeat lost'],
          [2, 1, 'Propose Recover(key, e=5)'],
          [1, 2, 'Quorum Commit (epoch=5)'],
          [0, 1, 'late Finish(epoch=4)'],
          [1, 0, 'Rejected(StaleEpoch)'],
        ],
        steps: [
          ['cluster', 'Зависание старого владельца A (epoch 4)', 'Воркер A перестал отвечать на пробы SWIM, но физически процесс ещё жив и дорабатывает старый ход.', 'Worker A holds Ticket(epoch=4, seq=12)'],
          ['cluster', 'Кандидат B запрашивает Recover', 'SWIM/HRW лишь предлагает кандидата — право владения выдаёт только кворумная запись в Paxos.', 'Replica::propose(Command::Recover { worker: B })'],
          ['cluster', 'Кворум 2 из 3 фиксирует epoch = 5 на диск', 'DiskReplicaStore выполняет atomic rename + fsync на большинстве голосующих узлов.', 'Committed { owner: B, epoch: 5 }'],
          ['cluster', 'Запоздавший Finish от зомби-воркера A', 'Воркер A отвис и пытается закоммитить результат со старым билетом эпохи 4.', 'Command::Finish { epoch: 4, snapshot_stale }'],
          ['core', 'Детерминированный отказ Machine', 'Конечный автомат в каждой реплике сравнивает 4 < 5 и отвергает запись без единого повреждения состояния.', 'Outcome::Rejected(StaleEpoch { got: 4, current: 5 })'],
        ],
      },
      {
        id: 'esp32',
        title: 'ESP32 #![no_std]: FlashStore и MQTT 5 без Tokio',
        summary: 'Тот же самый Aggregate работает прямо на микроконтроллере с ограниченной RAM.',
        actors: ['Sensor IRQ', 'Local Entity', 'FlashStore', 'MQTT 5'],
        arrows: [
          [0, 1, 'Command::Visit(id=7)'],
          [1, 1, 'decide → evolve (#![no_std])'],
          [1, 2, 'write dual-slot CRC32'],
          [1, 3, 'publish WireFrame (QoS 1)'],
          [3, 1, 'WireFrame::Ack -> clear pending'],
        ],
        steps: [
          ['channels', 'Локальный сигнал прошивки', 'Прошивка формирует команду с монотонным ID без heap-аллокаций HTTP или Tokio.', 'Visit { cmd_id: 7, sensor: 0x04 }'],
          ['core', 'Синхронный шаг Aggregate', 'Entity проверяет, что предыдущий факт уже подтверждён, и вызывает чистый decide → evolve.', 'Entity::apply(Visit) -> Ok(Visited)'],
          ['storage', 'Двухслотовая запись во флеш (CRC32)', 'FlashStore чередует два слота с контрольной суммой IEEE CRC32, переживая обрыв питания.', 'FlashStore::commit(slot_b, crc32_ok)'],
          ['channels', 'Отправка кадра по MQTT 5', 'Sans-I/O движок MQTT 5 кодирует канонический CBOR-кадр и ждёт прикладного подтверждения.', 'Mqtt5::publish(cbor_frame)'],
          ['core', 'Снятие блокировки после Ack', 'PUBACK подтверждает только брокер; лишь WireFrame::Ack от сервера освобождает слот pending на плате.', 'Entity::ack(cmd_id=7) -> Idle'],
        ],
      },
      {
        id: 'durable-agent-hitl',
        title: 'AI-агент: CALM -> ReAct -> HITL -> MCP и OTel',
        summary: 'Журналируемый вызов инструмента с подтверждением человека, защитой секретов MCP и трассировкой gen_ai.*.',
        actors: ['Omni / CALM', 'DurableAgentRunner', 'StepJournal / DB', 'Human / MCP'],
        arrows: [
          [0, 1, 'CalmDecision::RunAgentLoop'],
          [1, 2, 'StepJournal commit llm:0'],
          [1, 3, 'HITL OmniScreen @rev=4'],
          [3, 1, 'Approve -> Grant<ToolApproved>'],
          [1, 3, 'MCP call (SecretString, traceparent)'],
        ],
        steps: [
          ['channels', 'Свободный текст через CalmBridge', 'Слэш-команды отрабатывают за 0 токенов; свободный запрос эскалируется в DurableAgentRunner с W3C traceparent.', 'CalmDecision::RunAgentLoop'],
          ['storage', 'Запись шага LLM в StepJournal', 'Ответ модели фиксируется под step_id = llm:0: рестарт процесса не сожжёт токены повторно.', 'StepJournal::complete("llm:0", usage)'],
          ['runtime', 'Пауза HITL и карточка @rev', 'Инструмент без readOnlyHint=true ставит запуск на паузу и рендерит [Approve / Edit Args / Reject] с таймаутом ScheduleOp.', 'PendingApproval { rev: 4, awakeable }'],
          ['core', 'Выдача !Sync Grant<ToolApproved>', 'Клик проверяет ApprovalTarget и JSON Schema; только после этого выдаётся несериализуемое доказательство Grant<ToolApproved>.', 'Grant<ToolApproved>'],
          ['channels', 'Вызов MCP и спан gen_ai.*', 'CredentialProvider подставляет SecretString в момент вызова; relega-otel пишет execute_tool без утечки промптов.', 'mcp::call_tool(traceparent) -> Ok'],
        ],
      },
    ],
  },
  en: {
    metaTitle: 'Architecture — Relega',
    metaDescription:
      'Interactive architecture breakdown of Relega: 4 system strata, engineering approaches (FIFO, Sans-I/O, Outbox, Fencing), double-entry transactional actors, and applied scenarios.',
    nav: [
      ['map', '01', 'System Map', 'Map'],
      ['approaches', '02', 'Approaches & Invariants', 'Approaches'],
      ['ledger', '03', 'Transactional Actors', 'Ledgers'],
      ['flows', '04', 'Applied Scenarios', 'Flows'],
      ['diff', '05', 'Architecture Diff', 'Diff'],
    ],
    ui: {
      homeStamp: 'ENGINEERING BREAKDOWN · RELEGA CORE',
      homeTitle: 'Relega Architecture',
      homeLead:
        'How one `#![no_std]` core separates pure domain decisions (`decide → evolve`), state ownership (FIFO / SQLite / Paxos), and channel I/O — powering transactional ledgers, Telegram/LLM, and Discord.',
      ctaLedger: 'Transactional Workbench',
      ctaApproaches: 'Approaches & Invariants',
      ctaFlows: 'Applied Scenarios',
      layersHeading: 'Four system strata',
      backMap: 'Back to system map',
      backFlows: 'All scenarios',
      scenariosHeading: 'Related scenarios',
      filesHeading: 'Source files & docs chapters',
      viewStack: '4 Strata (Isometric)',
      viewRoutes: 'Route Graph',
      hintStack: 'Click any stratum on the diagram to inspect boundaries',
      hintRoutes: 'Three ownership hosts executing the exact same Program',
      hintFlow: 'Click any step directly on the sequence diagram',
      approachesStamp: 'CORE ENGINEERING APPROACHES',
      approachesTitle: 'Why Relega is designed this way',
      approachesLead:
        'No slogans — five concrete architectural boundaries comparing what breaks in naive async code against the exact type-level or protocol mechanism Relega enforces.',
      ledgerStamp: 'INTERACTIVE WORKBENCH · DOUBLE-ENTRY LEDGER',
      ledgerTitle: 'Transactional Actors & Double-Entry Accounting',
      ledgerLead:
        'A live financial ledger actor built on Relega `Aggregate`: per-key strict serialization, double-entry balance (`Σ Debits = Σ Credits`), 128-bit idempotency, two-phase holds, and linked batches.',
      ledgerInvariantOk: 'INVARIANT OK · Σ DEBITS = Σ CREDITS',
      ledgerColAccount: 'Account (Actor Key)',
      ledgerColDebits: 'Debits Posted',
      ledgerColPending: 'Pending Hold',
      ledgerColCredits: 'Credits Posted',
      ledgerColAvail: 'Available',
      ledgerJournalHeading: 'Immutable Transfer & Receipt Journal (WAL / Receipts)',
      ledgerReset: 'Reset Workbench',
      flowsStamp: 'APPLIED & CLUSTER SCENARIOS',
      flowsTitle: 'Step-by-step trace player',
      flowsLead:
        'Trace how an event crosses adapters, FIFO mailboxes, pure core logic, durable storage, and crash recovery across Telegram/LLM, Discord, Omni-Channel, SQLite WAL, Paxos, and ESP32.',
      stepOf: (s, total) => `Step ${s} of ${total}`,
      stepCount: (n) => `${n} steps`,
      previousStep: 'Prev',
      pause: 'Pause',
      autoplay: 'Auto',
      restart: 'Restart',
      next: 'Next',
      searchPlaceholder: 'Layer, approach, ledger, or flow…',
      searchEmpty: 'Nothing found. Try “FIFO”, “Paxos”, “outbox”, or “ledger”.',
      searchTypes: {
        layer: 'Layer',
        approach: 'Approach',
        ledger: 'Ledger',
        flow: 'Scenario',
      },
      routeNodes: [
        'Channel Adapter',
        'Event & key',
        'Tokio Registry',
        'RAM FIFO queue',
        'DurableHost',
        'SQLite / Postgres WAL',
        'Paxos Cluster',
        'Replicated log',
        'Program Core',
        'decide → evolve',
      ],
    },
    layers: [
      {
        id: 'channels',
        num: '01',
        title: 'Channels & Adapters',
        sub: 'Telegram · Discord · Omni · Web · ESP32',
        plate: 'hero-layers/layer-1-channels.png',
        summary:
          'Adapters translate external wire formats into typed events and extract the actor key without coupling network transport to domain state.',
        points: [
          [
            'Telegram & LLM Streaming',
            'Extracts `(chat_id, sender_id)`. Supports native `sendMessageDraft` via `DraftRegistry` for streaming LLM outputs and advances polling offsets strictly after admission.',
            'docs/bot-api-10.5.md',
          ],
          [
            'Native Discord Client',
            '552 generated OpenAPI models, Gateway sharding, Components V2, automatic <3s deferral, and `require_perm` capability checks with no external wrapper crates.',
            'docs/discord-guide.md',
          ],
          [
            'Omni-Channel Sessions (`relega-omni`)',
            'Normalizes Telegram, Discord, and WebSockets into one `OmniEvent`. One-time `/link <code>` binds multiple platforms onto a single shared actor.',
            'docs/omni-channel.md',
          ],
          [
            'Embedded ESP32 & MQTT 5',
            'Firmware sends commands directly to `Aggregate` with zero HTTP or Telegram crates, confirming commit via `WireFrame::Ack`.',
            'docs/esp32.md',
          ],
        ],
        files: ['docs/bot-api-10.5.md', 'docs/discord-guide.md', 'docs/omni-channel.md', 'docs/esp32.md'],
        flows: ['telegram-llm', 'discord', 'omni', 'esp32'],
      },
      {
        id: 'runtime',
        num: '02',
        title: 'FIFO Runtime & Supervision',
        sub: 'relega-tokio · Registry · Backpressure',
        plate: 'hero-layers/layer-2-runtime.png',
        summary:
          'Owns in-process actor lifecycles: strictly one owner and one bounded FIFO mailbox per key eliminate race conditions and cross-user head-of-line stalls.',
        points: [
          [
            'Per-Key Mailbox Serialization',
            'Double-clicks or concurrent transfers targeting the same key queue strictly in arrival order while unrelated keys run concurrently.',
            'crates/tokio/README.md',
          ],
          [
            'Bounded Backpressure',
            'Overflowing a single hot key fails cleanly rather than exhausting global process RAM or starving quiet actors.',
            'docs/architecture.md',
          ],
          [
            'Panic Isolation & Graceful Drain',
            'A handler panic stays isolated to one turn. On `SIGTERM`, runners stop admitting new updates and drain in-flight work cleanly.',
            'docs/operations.md',
          ],
          [
            'Durable AI Agents, MCP & OpenTelemetry',
            'Journaled ReAct loop (`StepJournal`), HITL approvals with `Grant<ToolApproved>`, fail-closed MCP (`rmcp`), and end-to-end W3C `traceparent` (`relega-otel`).',
            'docs/agents.md',
          ],
        ],
        files: ['docs/architecture.md', 'crates/tokio/README.md', 'docs/agents.md', 'docs/mcp.md', 'docs/otel.md'],
        flows: ['telegram-llm', 'discord', 'durable-agent-hitl', 'durable-crash'],
      },
      {
        id: 'core',
        num: '03',
        title: '#![no_std] Core & DSLs',
        sub: 'relega-core · Aggregate · Grant<T> · DialogForm',
        plate: 'hero-layers/layer-3-core.png',
        summary:
          'Pure core free of Tokio, HTTP, and database drivers. Houses the actor model, pure `Aggregate` (`decide → evolve`), static DI, and compile-time capability proofs.',
        points: [
          [
            'Pure Aggregates (`decide → evolve`)',
            '`decide(&state, &cmd)` validates invariants with zero I/O and returns a past-tense fact or refusal; `evolve(&mut state, &event)` applies facts deterministically.',
            'crates/core/src/domain.rs',
          ],
          [
            'Static DI (`Res<T>`) & Permissions (`Grant<T>`)',
            'Missing dependencies fail `cargo build`. `Grant<T>` is `!Sync + !Clone` so authorization proofs can never leak into persisted session state.',
            'docs/dependency-injection.md',
          ],
          [
            'Live Dialogs & `@rev` Fencing',
            '`DialogForm` and `dialog!` compile single-message flows with const-checked ≤64-byte callbacks and stale-click revision fencing.',
            'docs/dialogs.md',
          ],
        ],
        files: ['crates/core/src/lib.rs', 'crates/core/src/domain.rs', 'docs/architecture.md'],
        flows: ['telegram-llm', 'omni', 'esp32'],
      },
      {
        id: 'cluster',
        num: '04',
        title: 'Storage & Paxos Cluster',
        sub: 'SQLite WAL · PostgreSQL · relega-cluster · mTLS',
        plate: 'hero-layers/layer-4-cluster.png',
        summary:
          'Defines what survives OS crashes and network partitions: two-transaction `DurableHost` with outbox and zero-dependency Sans-I/O Multi-Slot Paxos.',
        points: [
          [
            'Two-Transaction `DurableHost`',
            'SQLite WAL (`synchronous=FULL`) and PostgreSQL commit state, receipts, and deferred outbox intents inside a single ACID transaction.',
            'docs/storage.md',
          ],
          [
            'Sans-I/O Multi-Slot Paxos (`relega-cluster`)',
            '`Replica::step(&mut self, Event) -> Vec<Action>` never touches clocks, sockets, or files. Zero external dependencies enforced by `cargo relega graph`.',
            'docs/cluster.md',
          ],
          [
            'Epoch Fencing & Joint Consensus',
            'Planned `Drain → Activate` and unplanned `Recover` bump the owner epoch: any zombie worker’s late `Finish` is deterministically rejected as `Stale`.',
            'docs/cluster.md',
          ],
          [
            'Formal TLA+ / TLC Verification',
            'Consensus, ownership handoff, and compaction specs in `specs/tla/` pass TLC (0 violations across >105M states) plus 256-seed DST.',
            'docs/diagrams/README.md',
          ],
        ],
        files: ['docs/storage.md', 'docs/cluster.md', 'docs/messaging.md'],
        flows: ['durable-crash', 'paxos-handoff'],
      },
    ],
    approaches: [
      {
        id: 'fifo-vs-locks',
        num: '01',
        layer: 'runtime',
        title: 'Per-Key FIFO Actors instead of shared locks & races',
        crate: 'relega-tokio::Registry',
        problemTitle: 'Naive approach (free async handlers + shared pool)',
        problem:
          'Two rapid clicks or duplicate transfer packets execute concurrently. Both handlers read the same balance, both pass validation, and double-spend occurs — while ad-hoc `Mutex<HashMap>` invites deadlocks and global contention.',
        solutionTitle: 'Relega mechanism (one owner & FIFO mailbox per key)',
        solution:
          '`Registry` assigns each key (account, chat, room) a single owner backed by a bounded FIFO queue. Concurrent inputs for one key serialize cleanly while thousands of other keys execute in full parallel.',
        code: `let registry = Registry::keyed(program, Account::default, |ev: &TransferEvent| {\n    Some(ev.debit_account_id)\n})
    .mailbox_capacity(64);`,
      },
      {
        id: 'sans-io',
        num: '02',
        layer: 'core',
        title: 'Pure decide → evolve & Sans-I/O protocol core',
        crate: 'relega-core · relega-cluster',
        problemTitle: 'Naive approach (domain rules tangled with SQL & HTTP)',
        problem:
          'Business logic awaits `reqwest` and `sqlx` inline. Testing rare partitions or crash windows demands flaky Docker mocks, and the core cannot run on embedded hardware.',
        solutionTitle: 'Relega mechanism (synchronous step -> emitted actions)',
        solution:
          'Both domain aggregates (`decide`/`evolve`) and consensus (`Replica::step(&mut self, Event) -> Vec<Action>`) never touch clocks, sockets, or disks. Identical code runs on servers, ESP32 `#![no_std]`, and the deterministic simulator `sim::Network`.',
        code: `let actions: Vec<Action> = replica.step(Event::Received { from: peer, message: msg });
// External driver (Tokio TCP+mTLS or sim::Network) executes Persist / Send / Schedule`,
      },
      {
        id: 'two-tx-outbox',
        num: '03',
        layer: 'storage',
        title: 'Two-Transaction Turns & Honest Outbox Unknown Boundary',
        crate: 'relega-storage · relega-sqlite · relega-postgres',
        problemTitle: 'Naive approach (HTTP call inside a DB transaction)',
        problem:
          'Sending HTTP before `COMMIT` leaks external side effects if the process dies before commit; sending HTTP after `COMMIT` loses the effect if the host crashes in between.',
        solutionTitle: 'Relega mechanism (ACID Outbox + explicit Unknown state)',
        solution:
          '`TX 1` admits input; pure handler computes next state & deferred effects; `TX 2` atomically commits `(state + receipt + outbox)` with `fsync`. If a non-idempotent remote call crashes mid-flight, it stays `Unknown` until reconciled.',
        code: `// TX 2 (SQLite WAL synchronous=FULL / PostgreSQL) commits atomically:
// [new_state, receipt(cmd_id), inbox_cursor, outbox_intents[]] -> COMMIT`,
      },
      {
        id: 'epoch-fencing',
        num: '04',
        layer: 'cluster',
        title: 'Epoch Fencing & Live Ownership Handoff without split-brain',
        crate: 'relega-cluster · relega-cluster-net',
        problemTitle: 'Naive approach (missed heartbeat = immediate takeover)',
        problem:
          'Node A stalls for 5 seconds. Node B assumes A died and writes new state. Node A wakes up and overwrites newer commits with stale memory.',
        solutionTitle: 'Relega mechanism (monotonic epochs + quorum Recover)',
        solution:
          'SWIM/HRW reachability never authorizes writes. Only a quorum-committed `Claim`/`Recover` bumps the epoch; any late `Finish` from a zombie worker is deterministically rejected as `StaleEpoch`.',
        code: `// Planned handoff:   Drain(epoch=4) -> Activate(worker=B, epoch=5)
// Unplanned crash:   Recover(worker=B, epoch=5)
// Zombie Finish(4):  Outcome::Rejected(StaleEpoch)`,
      },
      {
        id: 'compile-time',
        num: '05',
        layer: 'channels',
        title: 'Compile-time boundaries instead of 3 AM production panics',
        crate: 'relega-macros · relega-core',
        problemTitle: 'Naive approach (string callbacks & dynamic DI maps)',
        problem:
          'Oversized Telegram callbacks (>64 bytes), missing runtime dependencies, or forgotten permission checks compile fine and crash on real user traffic.',
        solutionTitle: 'Relega mechanism (Grant<T>, Res<T>, const assertions)',
        solution:
          '`CallbackData` const-checks the 64-byte budget, `Res<T>` verifies `Provides<T>` on `AppDeps` at `cargo build`, and `Grant<IsAdmin>` (`!Sync + !Clone`) makes unguarded admin handlers unrepresentable.',
        code: `async fn refund(
    order: Callback<OrderAction>,
    _admin: Grant<IsAdmin>,               // !Sync + !Clone proof token
    ledger: Res<LedgerStore>,             // checked against AppDeps at build time
) -> BotResult {\n    ledger.refund(order.data).await?;\n    Ok(Change::Handled)\n}`,
      },
    ],
    ledgerScenarios: [
      {
        id: 'transfer',
        label: '01 · Double-Entry & Idempotency',
        title: 'Atomic Transfer + Duplicate & Tampered Retry Defense',
        desc: 'Every command carries a 128-bit `TransferId`. Execute a transfer, then replay the exact same network packet (`Duplicate`) and replay with a mutated amount (`Conflict`).',
        codeTitle: 'double_entry_actor.rs',
        code: CODE_TRANSFER,
      },
      {
        id: 'twophase',
        label: '02 · Two-Phase Hold (Reserve → Post / Void)',
        title: 'Pending Escrow Reservations (Two-Phase Hold)',
        desc: 'Step 1 locks `400` into `debits_pending` (immediately lowering available balance so concurrent spends fail with `ExceedsCredits`). Step 2 atomically posts (`Post`) or voids (`Void`) the hold.',
        codeTitle: 'two_phase_hold.rs',
        code: CODE_TWOPHASE,
      },
      {
        id: 'linked',
        label: '03 · Linked Batch & Outbox Crash',
        title: 'Linked Events (All-or-Nothing) & Unknown Outbox Recovery',
        desc: 'A linked `Payment(300)` + `Fee(15)` chain rolls back completely if any leg fails. Simulating an OS crash demonstrates SQLite WAL preserving the ledger while marking the webhook `Unknown`.',
        codeTitle: 'linked_batch_outbox.rs',
        code: CODE_LINKED,
      },
    ],
    flows: [
      {
        id: 'telegram-llm',
        title: 'Telegram: LLM Streaming via FIFO Actor',
        summary: 'How streaming LLM drafts stay race-free when users send rapid follow-up messages.',
        actors: ['Telegram', 'Adapter', 'FIFO Actor', 'LLM + Draft'],
        arrows: [
          [0, 1, 'Update #812 (Text)'],
          [1, 2, 'enqueue(chat, user)'],
          [2, 3, 'stream_draft(tokens)'],
          [3, 0, 'sendMessageDraft × N'],
          [2, 1, 'Change::Set(history)'],
        ],
        steps: [
          ['channels', 'Ingest Telegram Update', 'Adapter derives `(chat_id, user_id)` and tracks contiguous polling offsets.', 'Update { id: 812, key: (chat, user) }'],
          ['runtime', 'Enqueue in Per-Key Mailbox', 'Follow-up messages from the same user wait cleanly in FIFO order without racing state.', 'Mailbox::push(key) -> Ticket(#812)'],
          ['core', 'Run Handler with `Res<LlmClient>`', 'Static DI guarantees `LlmClient` exists in `AppDeps`; `State<ChatMem>` owns conversation context.', 'ask(Text, Res<LlmClient>, State<ChatMem>)'],
          ['channels', 'Native Draft Streaming', '`DraftRegistry` throttles token chunks over `sendMessageDraft` and finalizes the message.', 'DraftRegistry::flush -> sendMessageDraft'],
          ['core', 'Atomic State Transition', 'Only after the turn finishes does the actor commit `Change::Set(history)` and pop the next message.', 'Ok(Change::Set(history))'],
        ],
      },
      {
        id: 'discord',
        title: 'Discord: Components V2 & Auto-Defer',
        summary: 'Handling slash commands safely within Discord’s 3-second interaction deadline.',
        actors: ['Discord GW', 'DiscordRouter', 'Watchdog', 'Handler'],
        arrows: [
          [0, 1, 'INTERACTION_CREATE'],
          [1, 2, 'arm auto_defer(2.2s)'],
          [1, 3, 'require_perm(MANAGE_GUILD)'],
          [3, 0, 'reply_v2(ui! { container })'],
        ],
        steps: [
          ['channels', 'Gateway / Ed25519 Ingress', 'Native `relega-discord-types` decodes `/deploy` with no external wrapper crates.', 'Interaction::ApplicationCommand(OpsCmd::Deploy)'],
          ['runtime', '3-Second Deadline Watchdog', '`auto_defer(2_200ms)` sends `DeferredChannelMessage` automatically if upstream I/O slows down.', 'Watchdog::arm(Duration::from_millis(2200))'],
          ['core', 'Permission Proof Check', 'Role cache evaluates guild permissions; `ctx.require_perm` produces a typed capability grant.', 'let _grant = ctx.require_perm(MANAGE_GUILD)?'],
          ['channels', 'Components V2 Reply via `ui!`', 'The `ui!` macro compiles an ephemeral container with Ship / Cancel buttons.', 'ctx.reply_v2(panel, ephemeral: true)'],
        ],
      },
      {
        id: 'omni',
        title: 'Omni-Channel: One Actor Across Telegram, Discord & Web',
        summary: 'Linking accounts with one-time /link <code> to share a single live session.',
        actors: ['Telegram', 'Discord', 'OmniRouter', 'Shared Actor'],
        arrows: [
          [0, 2, '/link 849-201'],
          [2, 3, 'bind(TG, LinkedAccount#7)'],
          [1, 2, 'click "Escalate P1"'],
          [2, 3, 'same OmniKey::LinkedAccount(7)'],
          [3, 0, 'sync screen update'],
        ],
        steps: [
          ['channels', 'Link Request on Telegram', 'User submits the one-time code generated on Discord or Web.', 'OmniCommand::Link { code: "849-201" }'],
          ['storage', 'Atomic Key Binding', 'SQLite link store maps both channels onto OmniKey::LinkedAccount(7).', 'LinkStore::commit(tg_id -> account_7)'],
          ['channels', 'Action Clicked in Discord', 'Clicking Escalate P1 normalizes into the exact same OmniEvent.', 'OmniEvent::Action("esc") from Discord'],
          ['core', 'Single Shared OmniActor', 'Actor updates ticket state once with zero duplicated channel logic.', 'OmniActor::on_event(&mut state, ev)'],
          ['channels', 'Per-Channel Rendering', 'ChannelOptions applies Discord ephemeral, Telegram silent notification, and Web JSON tags.', 'OmniScreen::render(ChannelOptions)'],
        ],
      },
      {
        id: 'durable-crash',
        title: 'SQLite WAL: OS Crash Between Commit & Outbound HTTP',
        summary: 'How two-transaction DurableHost survives SIGKILL with zero double-spend.',
        actors: ['Ingress', 'SQLite WAL', 'Actor Core', 'Outbox'],
        arrows: [
          [0, 1, 'TX 1: admit(cmd_id=41)'],
          [1, 2, 'load state + decide/evolve'],
          [2, 1, 'TX 2: COMMIT state + outbox'],
          [1, 3, 'dispatch -> SIGKILL mid-HTTP!'],
          [3, 1, 'reboot -> status = Unknown'],
        ],
        steps: [
          ['storage', 'TX 1: Durable Admission', 'Command persists with fsync before acknowledging the client.', 'BEGIN IMMEDIATE -> INSERT inbox(cmd_id=41) -> COMMIT'],
          ['core', 'Pure Decision & Evolution', 'Aggregate::decide → evolve computes next state and deferred effects with zero I/O.', 'Outcome::Commit { state, effects: [Notify] }'],
          ['storage', 'TX 2: Single Atomic Commit', 'State, receipt, cursor, and outbox intents commit together under PRAGMA synchronous=FULL.', 'COMMIT (state_v2 + receipt_41 + outbox_1)'],
          ['cluster', 'Crash Mid-HTTP Dispatch', 'Worker writes a pre-send claim, fires HTTP, and dies before receiving the reply.', 'PreSendClaim(DeliveryId) -> CRASH'],
          ['storage', 'Honest Reboot Recovery', 'Retrying cmd_id=41 returns Duplicate. The in-flight non-idempotent effect stays Unknown until reconciled.', 'Recovery -> Outbox::Unknown (reconcile required)'],
        ],
      },
      {
        id: 'paxos-handoff',
        title: 'Paxos Cluster: Live Ownership Handoff & Zombie Fencing',
        summary: 'How monotonic epochs prevent split-brain writes when a stalled worker wakes up.',
        actors: ['Worker A (e=4)', 'Paxos Quorum', 'Worker B (e=5)'],
        arrows: [
          [0, 1, 'lag / heartbeat lost'],
          [2, 1, 'Propose Recover(key, e=5)'],
          [1, 2, 'Quorum Commit (epoch=5)'],
          [0, 1, 'late Finish(epoch=4)'],
          [1, 0, 'Rejected(StaleEpoch)'],
        ],
        steps: [
          ['cluster', 'Worker A (epoch 4) Stalls', 'Worker A misses SWIM probes while still holding an in-flight ticket from epoch 4.', 'Worker A holds Ticket(epoch=4, seq=12)'],
          ['cluster', 'Candidate B Proposes Recover', 'HRW placement only nominates B — ownership authority comes strictly from Paxos quorum.', 'Replica::propose(Command::Recover { worker: B })'],
          ['cluster', '2-of-3 Quorum Commits epoch = 5', 'DiskReplicaStore persists the new owner epoch via atomic rename + fsync.', 'Committed { owner: B, epoch: 5 }'],
          ['cluster', 'Zombie Worker A Sends Late Finish', 'Worker A recovers from pause and proposes Finish under expired epoch 4.', 'Command::Finish { epoch: 4, snapshot_stale }'],
          ['core', 'Deterministic Machine Rejection', 'Every replica compares 4 < 5 and rejects the stale commit with zero corruption.', 'Outcome::Rejected(StaleEpoch { got: 4, current: 5 })'],
        ],
      },
      {
        id: 'esp32',
        title: 'ESP32 #![no_std]: FlashStore & MQTT 5 with Zero Tokio',
        summary: 'Running the exact same Aggregate directly on a microcontroller.',
        actors: ['Sensor IRQ', 'Local Entity', 'FlashStore', 'MQTT 5'],
        arrows: [
          [0, 1, 'Command::Visit(id=7)'],
          [1, 1, 'decide → evolve (#![no_std])'],
          [1, 2, 'write dual-slot CRC32'],
          [1, 3, 'publish WireFrame (QoS 1)'],
          [3, 1, 'WireFrame::Ack -> clear pending'],
        ],
        steps: [
          ['channels', 'Firmware Interrupt Command', 'Firmware emits a monotonic command ID with zero HTTP or Tokio overhead.', 'Visit { cmd_id: 7, sensor: 0x04 }'],
          ['core', 'Synchronous Aggregate Step', 'Local Entity verifies no unacknowledged fact is pending and runs decide → evolve.', 'Entity::apply(Visit) -> Ok(Visited)'],
          ['storage', 'Dual-Slot CRC32 Flash Commit', 'FlashStore alternates A/B flash pages with IEEE CRC32 checksums to survive power loss.', 'FlashStore::commit(slot_b, crc32_ok)'],
          ['channels', 'Sans-I/O MQTT 5 Dispatch', 'Canonical CBOR payload publishes over MQTT 5 QoS 1 awaiting application ack.', 'Mqtt5::publish(cbor_frame)'],
          ['core', 'Release Pending Slot on Ack', 'PUBACK confirms the broker hop; WireFrame::Ack from the server clears pending state.', 'Entity::ack(cmd_id=7) -> Idle'],
        ],
      },
      {
        id: 'durable-agent-hitl',
        title: 'AI Agent: CALM -> ReAct -> HITL -> MCP & OTel',
        summary: 'Journaled tool execution with human approval, non-persisted MCP credentials, and gen_ai.* tracing.',
        actors: ['Omni / CALM', 'DurableAgentRunner', 'StepJournal / DB', 'Human / MCP'],
        arrows: [
          [0, 1, 'CalmDecision::RunAgentLoop'],
          [1, 2, 'StepJournal commit llm:0'],
          [1, 3, 'HITL OmniScreen @rev=4'],
          [3, 1, 'Approve -> Grant<ToolApproved>'],
          [1, 3, 'MCP call (SecretString, traceparent)'],
        ],
        steps: [
          ['channels', 'Free Text via CalmBridge', 'Slash commands run at 0 LLM tokens; free text escalates to DurableAgentRunner carrying W3C traceparent.', 'CalmDecision::RunAgentLoop'],
          ['storage', 'Commit LLM Step to StepJournal', 'Model output commits under step_id = llm:0 so process crashes never burn duplicate tokens.', 'StepJournal::complete("llm:0", usage)'],
          ['runtime', 'HITL Pause & @rev Card', 'Tools lacking readOnlyHint=true pause execution and render [Approve / Edit Args / Reject] with an atomic timeout.', 'PendingApproval { rev: 4, awakeable }'],
          ['core', 'Mint !Sync Grant<ToolApproved>', 'Click-time checks validate ApprovalTarget and JSON Schema before minting non-storable Grant<ToolApproved>.', 'Grant<ToolApproved>'],
          ['channels', 'MCP Execution & gen_ai.* Span', 'CredentialProvider resolves SecretString only at call time; relega-otel records execute_tool with prompts redacted.', 'mcp::call_tool(traceparent) -> Ok'],
        ],
      },
    ],
  },
};
