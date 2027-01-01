import type { ActorLesson } from './types';

export const ACTORS_LESSONS_PART1: ActorLesson[] = [
  {
    num: '01',
    slug: '01-why-actors',
    layer: 'core',
    docSlug: 'architecture',
    en: {
      title: 'Why Actors: Beyond Shared Locks',
      shortTitle: 'Why Actors',
      summary:
        'Why mutexes still fail on business invariants and cross-process boundaries, and how Hewitt’s isolated mailbox eliminates races by construction.',
      duration: '12 min',
      sections: [
        {
          heading: 'Where Shared Memory Breaks Down',
          paragraphs: [
            'Rust’s borrow checker eliminates data races on raw memory, yet business-level race conditions survive whenever two tasks read state, await I/O, and write back. Protecting two separate entities with two mutexes also invites classic lock-order deadlocks, and an in-process `Mutex` becomes invisible the moment a second server node joins the deployment.',
            'Carl Hewitt’s actor model (1973) inverts the default: never share mutable state across tasks. Wrap every entity’s state behind a single sequential mailbox so only one turn runs at a time for a given key.',
          ],
          bullets: [
            'Private state: only the owning actor mutates its state; callers interact strictly through typed messages.',
            'Sequential execution: one message finishes before the next starts for that key, eliminating read-modify-write interleavings.',
            'Three legal actions per message: update own state, send messages to other actors, or spawn/address new actors.',
          ],
        },
        {
          heading: 'Mapping the Mental Model to Relega',
          paragraphs: [
            'In Relega, every chat, order, account, or device is addressed by a canonical key inside a keyed actor runtime. Because state ownership belongs to one entity at a time, the same domain logic scales from a single process (`relega-tokio`) to a durable database host (`relega-storage`) and a replicated cluster (`relega-cluster`) without rewriting locking code.',
          ],
          callout: {
            label: 'Key Invariant',
            text: 'Isolation is per key, not global. Order #1042 processes turns strictly one at a time while Order #1043 runs in parallel on another worker thread.',
          },
        },
      ],
      codeBlocks: [
        {
          title: 'Lost update under shared state vs isolated actor turn',
          lang: 'rust',
          code: `// Anti-pattern: lock released across .await allows interleaved updates
let mut balance = shared_balance.lock().await;
let next = *balance - amount;
drop(balance); // another task can debit here!
charge_gateway(amount).await?;
*shared_balance.lock().await = next;

// Actor model in Relega: one serialized owner per account key
pub struct AccountState {
    pub balance_cents: i64,
}
// Every command for account #42 enters #42's FIFO mailbox
// and sees an exclusive, linear history of committed state.`,
        },
      ],
      quiz: [
        {
          id: 'q1-1',
          prompt: 'Why can a valid Rust program using `Arc<Mutex<T>>` still suffer from lost updates?',
          options: [
            'Because `Mutex` does not prevent UB in async Rust',
            'Because releasing a lock around an `.await` splits read and write into separate critical sections',
            'Because Tokio ignores mutex locks on multi-threaded runtimes',
          ],
          correctIndex: 1,
          explanation:
            'Memory safety prevents torn bytes, but releasing a lock before `.await` lets another task interleave between the read and the subsequent write.',
        },
        {
          id: 'q1-2',
          prompt: 'Which three actions can an actor legally perform when handling a message?',
          options: [
            'Mutate another actor’s memory directly, lock a global queue, or spawn a thread',
            'Update its own state, send messages to other actors, or create/address actors',
            'Suspend the OS scheduler, fork the process, or share raw pointers',
          ],
          correctIndex: 1,
          explanation:
            'Hewitt’s actor model restricts side effects to local state transition, message passing, and creating/addressing actors.',
        },
        {
          id: 'q1-3',
          prompt: 'Does serializing turns inside an actor bottleneck the whole service?',
          options: [
            'Yes, only one actor in the entire process can execute at any moment',
            'No, serialization is per actor key; different keys execute concurrently across workers',
            'Only if the actor uses Tokio instead of OS threads',
          ],
          correctIndex: 1,
          explanation:
            'Serialization applies only to one entity key. Thousands of independent keys run concurrently across worker threads.',
        },
      ],
    },
    ru: {
      title: 'Зачем акторы: пределы общих блокировок',
      shortTitle: 'Зачем акторы',
      summary:
        'Почему мьютексы не спасают от логических гонок и не работают между процессами, тогда как изолированный почтовый ящик исключает гонки самой архитектурой.',
      duration: '12 мин',
      sections: [
        {
          heading: 'Где ломается общая память с блокировками',
          paragraphs: [
            'Проверка заимствований в Rust защищает память от порчи байтов, но не спасает от логических гонок: стоит отпустить `Mutex` перед сетевым `.await`, как соседняя задача успеет прочитать старое значение и перезаписать итог. Блокировка двух сущностей в разном порядке приводит к взаимному зависанию, а локальный `Mutex` перестаёт работать, когда сервис вырастает до двух узлов.',
            'Акторная модель Карла Хьюитта (1973) меняет подход на обратный: задачи не делят общее изменяемое состояние. У каждой сущности свой владелец и последовательный почтовый ящик, поэтому в один момент времени по конкретному ключу выполняется строго один ход.',
          ],
          bullets: [
            'Закрытое состояние: менять его может только сам актор, внешние вызовы идут через типизированные сообщения.',
            'Последовательный ход: новое сообщение не стартует, пока не завершится текущее по этому ключу.',
            'Три допустимых действия на сообщение: обновить своё состояние, отправить сообщение другому актору или породить нового.',
          ],
        },
        {
          heading: 'Как эта модель устроена в Relega',
          paragraphs: [
            'В Relega каждый чат, заказ, счёт или устройство получает канонический ключ в реестре акторов. Поскольку владелец состояния всегда один, доменная логика переносится из одного процесса (`relega-tokio`) на персистентный хост (`relega-storage`) и в кластер (`relega-cluster`) без переписывания синхронизации.',
          ],
          callout: {
            label: 'Инвариант',
            text: 'Сериализация действует внутри одного ключа, а не на весь сервис. Заказ #1042 обрабатывается строго по очереди, пока заказ #1043 параллельно идёт на другом воркере.',
          },
        },
      ],
      codeBlocks: [
        {
          title: 'Потерянное обновление на Mutex против хода актора',
          lang: 'rust',
          code: `// Проблема: сброс блокировки перед .await открывает окно для гонки
let mut balance = shared_balance.lock().await;
let next = *balance - amount;
drop(balance); // другая задача успеет списать деньги здесь!
charge_gateway(amount).await?;
*shared_balance.lock().await = next;

// Актор в Relega: один последовательный владелец на ключ счёта
pub struct AccountState {
    pub balance_cents: i64,
}
// Все команды для счёта #42 попадают в его FIFO-очередь
// и видят линейную историю зафиксированных изменений.`,
        },
      ],
      quiz: [
        {
          id: 'q1-1',
          prompt: 'Почему корректная Rust-программа с `Arc<Mutex<T>>` всё равно может потерять обновление?',
          options: [
            '`Mutex` не гарантирует безопасность памяти в async Rust',
            'Снятие блокировки перед `.await` разрывает чтение и запись на две независимые критические секции',
            'Tokio игнорирует блокировки в многопоточном режиме',
          ],
          correctIndex: 1,
          explanation:
            'Компилятор защищает от гонки данных на уровне байтов, но между чтением и записью через `.await` может вклиниться другая задача.',
        },
        {
          id: 'q1-2',
          prompt: 'Какие три действия может выполнить актор при получении сообщения?',
          options: [
            'Изменить память соседа напрямую, заблокировать общую очередь или создать поток ОС',
            'Обновить собственное состояние, отправить сообщения другим акторам или адресовать/создать актора',
            'Остановить планировщик ОС, разделить процесс или передать сырой указатель',
          ],
          correctIndex: 1,
          explanation:
            'Классическая модель Хьюитта ограничивает актора локальным переходом состояния, отправкой сообщений и созданием акторов.',
        },
        {
          id: 'q1-3',
          prompt: 'Превращает ли последовательная очередь актора весь сервис в однопоточный?',
          options: [
            'Да, в процессе работает только один актор одновременно',
            'Нет, очередь сериализует события одного ключа; разные ключи исполняются параллельно',
            'Только при использовании Tokio вместо потоков ОС',
          ],
          correctIndex: 1,
          explanation:
            'Сериализация привязана к ключу сущности. Тысячи независимых ключей обрабатываются параллельно на пуле воркеров.',
        },
      ],
    },
  },
  {
    num: '02',
    slug: '02-handrolled-vs-registry',
    layer: 'runtime',
    docSlug: 'architecture',
    en: {
      title: 'Handrolled Actor vs Virtual `Registry`',
      shortTitle: 'Handrolled vs Registry',
      summary:
        'Why a naive Tokio `mpsc` + `oneshot` loop breaks in production (3 silent holes), and how Relega’s 32-shard virtual `Registry` holds zero idle tasks.',
      duration: '14 min',
      sections: [
        {
          heading: 'Three Holes in a Handrolled `mpsc` Actor',
          paragraphs: [
            'Writing your first actor in Rust takes 25 lines: spawn a `tokio::spawn` loop over an `mpsc::Receiver` and pass a `oneshot::Sender` for request-reply. In real services, that minimal loop immediately reveals three sharp failure modes.',
          ],
          bullets: [
            'Silent panics: dropping the `JoinHandle` swallows handler panics; callers suddenly get `RecvError` with zero trace or restart budget.',
            'Queued shutdown: sending a `Stop` enum variant behind 10,000 backlog messages cannot interrupt or evict a stuck actor.',
            'Unbounded idle footprint and missing deadlines: spawning one persistent Tokio task per chat or order leaks memory across millions of idle keys, and an `ask` without a deadline hangs forever.',
          ],
        },
        {
          heading: 'Virtual Actors in `relega-tokio`',
          paragraphs: [
            'Relega’s `Registry::keyed` compiles to a 32-shard `Actors` runtime backed by a fixed worker pool (`WorkerScheduler`) and a zero-`unsafe` O(1) `PendingTurnSet`. Idle actors hold zero Tokio tasks: a key is scheduled onto a worker only while its mailbox has pending work, then passivated cleanly when idle.',
            'When you need thread-per-core execution with `!Send` state (`Rc`, `RefCell`), `relega-tokio` also provides `LocalRegistry` running inside a `LocalSet` with identical mailbox semantics.',
          ],
          callout: {
            label: 'Two Call Patterns',
            text: 'Use `try_tell` for fire-and-forget dispatch with immediate backpressure feedback, and `ask` when the caller needs a typed reply with built-in `AskError::SelfDeadlock` detection.',
          },
        },
      ],
      codeBlocks: [
        {
          title: 'Keyed virtual-actor registry in relega-tokio',
          lang: 'rust',
          code: `use std::time::Duration;
use relega_tokio::{OverflowPolicy, PanicPolicy, Registry};

let actors = Registry::keyed(
    order_program(),
    OrderState::default,
    |ev: &OrderEvent| Some(ev.order_id.clone()),
)
.mailbox_capacity(32)
.max_in_flight(256)
.max_actors(50_000)
.overflow_policy(OverflowPolicy::Reject)
.panic_policy(PanicPolicy::KeepState)
.restart_budget(3, Duration::from_secs(60))
.idle_timeout(Some(Duration::from_secs(1800)))
.start()?;

// Non-blocking admission returns Ok(()) or RejectReason
actors.try_tell(OrderEvent::add_item("order-1042", 4900))?;`,
        },
      ],
      quiz: [
        {
          id: 'q2-1',
          prompt: 'What happens to a panic inside a handrolled `tokio::spawn` actor if you discard its `JoinHandle`?',
          options: [
            'Tokio automatically restarts the task with clean state',
            'The panic is silently swallowed and subsequent callers only see a closed channel',
            'The compiler forbids dropping a `JoinHandle`',
          ],
          correctIndex: 1,
          explanation:
            'Dropping a `JoinHandle` detaches the task; panics are captured inside the discarded handle rather than routed to lifecycle hooks or a restart budget.',
        },
        {
          id: 'q2-2',
          prompt: 'How many Tokio tasks does an idle actor hold inside `relega-tokio::Actors`?',
          options: [
            'One dedicated task per key until shutdown',
            'Zero; actors are multiplexed onto a fixed worker pool only when queued turns exist',
            'Two tasks: one for normal messages and one for timers',
          ],
          correctIndex: 1,
          explanation:
            '`relega-tokio` uses a virtual-actor scheduler with a fixed worker pool, so idle keys occupy no Tokio tasks.',
        },
        {
          id: 'q2-3',
          prompt: 'Why does putting `Stop` into the regular `mpsc` data channel fail under overload?',
          options: [
            '`mpsc` channels reject enum variants',
            '`Stop` waits behind every queued data message instead of arriving on a separate control lane',
            '`oneshot` channels cannot carry unit responses',
          ],
          correctIndex: 1,
          explanation:
            'Without an out-of-band control lane, shutdown or eviction commands sit behind the entire backlog.',
        },
      ],
    },
    ru: {
      title: 'Свой мини-актор против виртуального `Registry`',
      shortTitle: 'Мини-актор vs Registry',
      summary:
        'Три типовые дыры самописного цикла на `mpsc` + `oneshot` и как 32-шардовый реестр `relega-tokio` держит ноль Tokio-задач на простаивающих ключах.',
      duration: '14 мин',
      sections: [
        {
          heading: 'Три дыры самописного актора на `mpsc`',
          paragraphs: [
            'Первый актор на Rust пишется за 25 строк: цикл `tokio::spawn` поверх `mpsc::Receiver` и `oneshot::Sender` для ответа. В бою такая заготовка быстро вскрывает три системные проблемы.',
          ],
          bullets: [
            'Тихие паники: брошенный `JoinHandle` проглатывает панику обработчика; отправитель получает только закрытый канал (`RecvError`) без учёта перезапусков.',
            'Остановка в хвосте очереди: команда `Stop` в том же канале данных встаёт за десятью тысячами сообщений и не способна быстро остановить перегруженный актор.',
            'Цена простоя и зависания: отдельная живая Tokio-задача на каждый чат быстро съедает память, а `ask` без дедлайна висит бесконечно.',
          ],
        },
        {
          heading: 'Виртуальные акторы в `relega-tokio`',
          paragraphs: [
            '`Registry::keyed` строит 32-шардовый реестр `Actors` поверх фиксированного пула воркеров (`WorkerScheduler`) и O(1)-множества `PendingTurnSet` без `unsafe`. Простаивающий актор не держит ни одной Tokio-задачи: ключ попадает на воркер, только когда в его очереди есть ходы, а при простое пассивируется.',
            'Для сценариев thread-per-core с локальным `!Send`-состоянием (`Rc`, `RefCell`) в `relega-tokio` есть `LocalRegistry` на `LocalSet` с теми же гарантиями очереди.',
          ],
          callout: {
            label: 'Два режима отправки',
            text: 'Используйте `try_tell` для неблокирующей отправки с явным сигналом перегрузки (backpressure) и `ask` для типизированного ответа со встроенной проверкой `AskError::SelfDeadlock`.',
          },
        },
      ],
      codeBlocks: [
        {
          title: 'Настройка виртуального реестра в relega-tokio',
          lang: 'rust',
          code: `use std::time::Duration;
use relega_tokio::{OverflowPolicy, PanicPolicy, Registry};

let actors = Registry::keyed(
    order_program(),
    OrderState::default,
    |ev: &OrderEvent| Some(ev.order_id.clone()),
)
.mailbox_capacity(32)
.max_in_flight(256)
.max_actors(50_000)
.overflow_policy(OverflowPolicy::Reject)
.panic_policy(PanicPolicy::KeepState)
.restart_budget(3, Duration::from_secs(60))
.idle_timeout(Some(Duration::from_secs(1800)))
.start()?;

// Неблокирующий допуск возвращает Ok(()) или RejectReason
actors.try_tell(OrderEvent::add_item("order-1042", 4900))?;`,
        },
      ],
      quiz: [
        {
          id: 'q2-1',
          prompt: 'Что произойдёт при панике внутри самописного `tokio::spawn` актора, если `JoinHandle` отброшен?',
          options: [
            'Tokio автоматически перезапустит задачу с чистым состоянием',
            'Паника пропадёт без обработки, а клиенты увидят только закрытый канал',
            'Компилятор запретит отбрасывать `JoinHandle`',
          ],
          correctIndex: 1,
          explanation:
            'Отброшенный `JoinHandle` отвязывает задачу: паника остаётся внутри него и не попадает в жизненный цикл и бюджет перезапусков.',
        },
        {
          id: 'q2-2',
          prompt: 'Сколько Tokio-задач удерживает простаивающий актор внутри `relega-tokio::Actors`?',
          options: [
            'По одной выделенной задаче на каждый ключ до остановки сервиса',
            'Ноль: акторы планируются на фиксированный пул воркеров, только когда в очереди есть работа',
            'Две задачи: отдельно под сообщения и под таймеры',
          ],
          correctIndex: 1,
          explanation:
            '`relega-tokio` реализует модель виртуальных акторов поверх фиксированного пула воркеров, поэтому простой не тратит задачи.',
        },
        {
          id: 'q2-3',
          prompt: 'Почему команда `Stop` в обычном канале данных `mpsc` плохо работает при перегрузке?',
          options: [
            'Канал `mpsc` не поддерживает enum-сообщения',
            'Команда `Stop` ждёт в хвосте за всей очередью обычных сообщений вместо отдельной control-линии',
            'Канал `oneshot` не передаёт пустой ответ',
          ],
          correctIndex: 1,
          explanation:
            'Без внеполосного управляющего канала остановка или выселение не могут обогнать затор пользовательских сообщений.',
        },
      ],
    },
  },
  {
    num: '03',
    slug: '03-mailbox-backpressure',
    layer: 'runtime',
    lab: 'mailbox',
    docSlug: 'operations',
    en: {
      title: 'Bounded Mailboxes, Priority Lanes & Backpressure',
      shortTitle: 'Mailbox & Backpressure',
      summary:
        'Why unbounded mailboxes cause OOM crashes, how Relega splits Control / High / Normal lanes, and how `OverflowPolicy` and `InFlightBudget` shed load.',
      duration: '16 min',
      sections: [
        {
          heading: 'Unbounded Queues Are Silent OOM Bombs',
          paragraphs: [
            'If producers enqueue faster than a slow database or upstream API drains turns, an unbounded mailbox grows until the OS OOM-killer terminates the entire process. Production actor runtimes make capacity explicit at two levels: per-actor mailbox capacity and global in-flight admission budget.',
          ],
          bullets: [
            'Bounded mailbox (default 32): each actor caps queued turns and applies `OverflowPolicy::{Reject, DropOldest, Coalesce}` explicitly.',
            'Three-lane priority: out-of-band Control Lane (admin edits, timers, evictions — never blocked by a full turn queue), `Priority::High`, and `Priority::Normal`.',
            'Global `InFlightBudget` (default 100 across 32 cache-line-padded shards): rejects excess traffic with `RejectReason::Capacity` before memory spikes.',
          ],
        },
        {
          heading: 'Choosing the Right `OverflowPolicy`',
          paragraphs: [
            '`Reject` is the safest default for financial or transactional commands: callers receive `RejectReason::Full` immediately and can return HTTP 429 or retry cleanly. `DropOldest` fits telemetry streams where fresh readings matter more than stale ones. `Coalesce` merges consecutive updates in the same priority lane in place (for example, collapsing rapid typing or streaming cursor updates).',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Priority admission and explicit backpressure handling',
          lang: 'rust',
          code: `use relega_tokio::{Priority, RejectReason};

match actors.try_tell_with_priority(event, Priority::High) {
    Ok(()) => {}
    Err(RejectReason::Full) => return StatusCode::TOO_MANY_REQUESTS,
    Err(RejectReason::Capacity) => return StatusCode::SERVICE_UNAVAILABLE,
    Err(RejectReason::RestartLimit) => {
        // Key is quarantined; inspect in relega-observer (2:Actors)
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    Err(other) => tracing::warn!(?other, "admission rejected"),
}`,
        },
      ],
      labTitle: 'Interactive Lab: Relega Mailbox, Lanes & Backpressure',
      labIntro:
        'Switch between `OverflowPolicy::Reject`, `DropOldest`, and `Coalesce`. Fire Burst ×5, inject a Control signal while the mailbox is full, and step through strict Control -> High -> Normal dispatch.',
      quiz: [
        {
          id: 'q3-1',
          prompt: 'Which lane is still accepted even when an actor’s turn mailbox is 100% full?',
          options: [
            '`Priority::Normal`',
            'The out-of-band Control lane (admin edits, timers, eviction)',
            'No signals can enter until all turns finish',
          ],
          correctIndex: 1,
          explanation:
            'Relega separates an out-of-band control lane (default capacity 64) so operators and timers can still control a saturated actor.',
        },
        {
          id: 'q3-2',
          prompt: 'When is `OverflowPolicy::DropOldest` a dangerous choice?',
          options: [
            'For live sensor gauges where only the newest reading matters',
            'For payment or order-state commands where dropping a turn silently loses business intent',
            'When `mailbox_capacity` is set to `32`',
          ],
          correctIndex: 1,
          explanation:
            '`DropOldest` intentionally discards older queued turns (resolving their tickets as `TurnError::ActorStopped`). Financial and transactional workflows should use `Reject`.',
        },
        {
          id: 'q3-3',
          prompt: 'What does `RejectReason::Capacity` indicate compared to `RejectReason::Full`?',
          options: [
            '`Capacity` means the global `InFlightBudget` is exhausted; `Full` means this specific actor’s mailbox hit its limit',
            'They are identical aliases',
            '`Capacity` means disk space ran out',
          ],
          correctIndex: 0,
          explanation:
            '`RejectReason::Full` is local to one actor’s mailbox; `RejectReason::Capacity` protects the entire process via the global `InFlightBudget`.',
        },
      ],
    },
    ru: {
      title: 'Ограниченный почтовый ящик, приоритеты и backpressure',
      shortTitle: 'Mailbox и backpressure',
      summary:
        'Почему безлимитная очередь приводит к OOM, как Relega разделяет полосы Control / High / Normal и как `OverflowPolicy` с `InFlightBudget` сбрасывают лишнюю нагрузку.',
      duration: '16 мин',
      sections: [
        {
          heading: 'Безлимитная очередь как скрытый OOM',
          paragraphs: [
            'Если входящие события приходят быстрее, чем медленная БД или внешний API успевает их обрабатывать, безграничный почтовый ящик растёт, пока OOM-killer ОС не завершит процесс. Продакшн-рантайм ограничивает нагрузку на двух уровнях: ёмкостью очереди одного актора и глобальным бюджетом одновременных ходов.',
          ],
          bullets: [
            'Ограниченный mailbox (по умолчанию 32): каждый актор задаёт предел очереди и явную политику `OverflowPolicy::{Reject, DropOldest, Coalesce}`.',
            'Три полосы приоритетов: внеполосная Control Lane (админ-операции, таймеры и выселение не блокируются полной очередью ходов), `Priority::High` и `Priority::Normal`.',
            'Глобальный `InFlightBudget` (по умолчанию 100 в 32 шардах с выравниванием по кэш-линиям): отсекает перегрузку через `RejectReason::Capacity` до скачка памяти.',
          ],
        },
        {
          heading: 'Выбор `OverflowPolicy` под задачу',
          paragraphs: [
            '`Reject` подходит по умолчанию для платежей и заказов: отправитель сразу получает `RejectReason::Full` и может вернуть HTTP 429 или повторить позже. `DropOldest` уместен для телеметрии, где свежее показание важнее старого. `Coalesce` склеивает соседние обновления в хвосте той же полосы (например, частые обновления статуса или стрима).',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Приоритетный допуск и явная обработка backpressure',
          lang: 'rust',
          code: `use relega_tokio::{Priority, RejectReason};

match actors.try_tell_with_priority(event, Priority::High) {
    Ok(()) => {}
    Err(RejectReason::Full) => return StatusCode::TOO_MANY_REQUESTS,
    Err(RejectReason::Capacity) => return StatusCode::SERVICE_UNAVAILABLE,
    Err(RejectReason::RestartLimit) => {
        // Ключ в карантине; диагностика в relega-observer (2:Actors)
        return StatusCode::SERVICE_UNAVAILABLE;
    }
    Err(other) => tracing::warn!(?other, "admission rejected"),
}`,
        },
      ],
      labTitle: 'Интерактивная лаборатория: Mailbox, полосы и backpressure',
      labIntro:
        'Переключайте `OverflowPolicy::{Reject, DropOldest, Coalesce}`, запустите «Всплеск ×5», добавьте Control-сигнал при заполненной очереди и проверьте строгий порядок Control -> High -> Normal.',
      quiz: [
        {
          id: 'q3-1',
          prompt: 'Какая полоса продолжает принимать команды даже при полностью заполненной очереди ходов?',
          options: [
            '`Priority::Normal`',
            'Внеполосная Control Lane (админ-правки, таймеры, выселение)',
            'Никакая, пока не завершатся все ходы',
          ],
          correctIndex: 1,
          explanation:
            'Relega выделяет отдельную управляющую линию (по умолчанию 64 слота), чтобы перегруженный актор оставался управляемым.',
        },
        {
          id: 'q3-2',
          prompt: 'Когда `OverflowPolicy::DropOldest` опасна?',
          options: [
            'Для датчиков телеметрии, где нужно последнее измерение',
            'Для платёжных и доменных команд, где сброс старого хода тихо потеряет действие клиента',
            'Когда `mailbox_capacity` равен `32`',
          ],
          correctIndex: 1,
          explanation:
            '`DropOldest` намеренно вытесняет старые ходы (их тикеты завершаются как `TurnError::ActorStopped`). Для транзакций безопаснее `Reject`.',
        },
        {
          id: 'q3-3',
          prompt: 'Чем `RejectReason::Capacity` отличается от `RejectReason::Full`?',
          options: [
            '`Capacity` означает исчерпание глобального `InFlightBudget`, а `Full` относится к очереди конкретного актора',
            'Это синонимы',
            '`Capacity` возникает при нехватке места на диске',
          ],
          correctIndex: 0,
          explanation:
            '`RejectReason::Full` защищает очередь одного ключа, а `RejectReason::Capacity` ограничивает суммарную нагрузку всего процесса через `InFlightBudget`.',
        },
      ],
    },
  },
  {
    num: '04',
    slug: '04-decide-evolve',
    layer: 'core',
    docSlug: 'architecture',
    en: {
      title: 'Pure Core: `decide -> evolve` & State Isolation',
      shortTitle: 'Pure Core decide -> evolve',
      summary:
        'Why mixing SQL queries, HTTP calls, and state mutation inside one handler breaks replay, and how Relega’s `#![no_std]` `Aggregate` keeps domain logic pure.',
      duration: '14 min',
      sections: [
        {
          heading: 'Separating Decisions from Side Effects',
          paragraphs: [
            'When an actor handler mutates in-memory fields, calls a payment gateway, and writes to SQLite in one async function, every retry or crash replay risks repeating external I/O or leaving half-mutated memory behind. Extracting pure transition logic solves both determinism and portability.',
            'Relega’s `Aggregate` trait in `relega-core` splits every transition into two pure functions with zero I/O: `decide(&self, &Command) -> Result<Event, Rejection>` validates business rules and emits a domain fact; `evolve(&self, &Event) -> Self` folds that fact into the next immutable state.',
          ],
          bullets: [
            'Replay safety: recovering from a log or snapshot calls only `evolve`, never `decide` or external clients.',
            'One core, many hosts: the exact same `#![no_std]` `Aggregate` runs in memory, on SQLite/Postgres/Redis `DurableActors`, across a Paxos cluster (`ClusterAggregate`), and on ESP32 flash.',
            'For async multi-channel handlers (`Plugin::handle`), Relega still enforces atomic commit semantics via `Change::{Pass, Handled, Set, Reply, SetAndReply}`: state commits only on `Ok`.',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Pure Aggregate (decide -> evolve) in relega-core',
          lang: 'rust',
          code: `use relega_core::domain::Aggregate;

#[derive(Clone, Default)]
pub struct LedgerAccount {
    pub balance: i64,
    pub frozen: bool,
}

pub enum Cmd { Deposit(i64), Withdraw(i64) }
pub enum Ev { Deposited(i64), Withdrawn(i64) }
pub enum Reject { Frozen, InsufficientFunds, NonPositive }

impl Aggregate for LedgerAccount {
    type Command = Cmd;
    type Event = Ev;
    type Rejection = Reject;

    fn decide(&self, cmd: &Cmd) -> Result<Ev, Reject> {
        if self.frozen { return Err(Reject::Frozen); }
        match *cmd {
            Cmd::Deposit(n) if n > 0 => Ok(Ev::Deposited(n)),
            Cmd::Withdraw(n) if n > 0 && self.balance >= n => Ok(Ev::Withdrawn(n)),
            Cmd::Withdraw(n) if n > 0 => Err(Reject::InsufficientFunds),
            _ => Err(Reject::NonPositive),
        }
    }

    fn evolve(&self, ev: &Ev) -> Self {
        let mut next = self.clone();
        match *ev {
            Ev::Deposited(n) => next.balance += n,
            Ev::Withdrawn(n) => next.balance -= n,
        }
        next
    }
}`,
        },
      ],
      quiz: [
        {
          id: 'q4-1',
          prompt: 'Which method is invoked when replaying committed events from a durable log or cluster WAL?',
          options: [
            'Both `decide` and external HTTP effects',
            'Only `evolve`, because the event was already decided and committed',
            'Only `decide`, discarding the stored event',
          ],
          correctIndex: 1,
          explanation:
            'Committed events are historical facts; replay applies `evolve` deterministically without re-validating or re-running I/O.',
        },
        {
          id: 'q4-2',
          prompt: 'In an async Relega `Plugin::handle`, when is the actor’s state updated?',
          options: [
            'Mutated in place before `.await` calls',
            'Only when the handler returns `Ok(Change::Set(next))` or `Ok(Change::SetAndReply(next, reply))`',
            'Even if the handler returns `Err` or panics',
          ],
          correctIndex: 1,
          explanation:
            '`Actor<S, M>` borrows `&S` immutably during the turn and commits the replacement state only on `Ok(Change::Set | SetAndReply)`.',
        },
      ],
    },
    ru: {
      title: 'Чистое ядро `decide -> evolve` и изоляция состояния',
      shortTitle: 'Ядро decide -> evolve',
      summary:
        'Почему смешивание SQL, HTTP и мутации состояния в одном обработчике ломает воспроизведение и как `#![no_std]` `Aggregate` в Relega разделяет решение и эффекты.',
      duration: '14 мин',
      sections: [
        {
          heading: 'Отделяем бизнес-решение от ввода-вывода',
          paragraphs: [
            'Если обработчик актора одновременно правит поля в памяти, ходит в платёжный шлюз и пишет в базу, любой повтор после сбоя рискует продублировать внешний запрос или оставить память в полуобновлённом виде. Вынос чистых переходов решает проблему воспроизводимости и переносимости сразу.',
            'Трейт `Aggregate` в `relega-core` делит ход на две чистые функции без I/O: `decide(&self, &Command) -> Result<Event, Rejection>` проверяет инварианты и выдаёт доменное событие, а `evolve(&self, &Event) -> Self` сворачивает событие в новое состояние.',
          ],
          bullets: [
            'Безопасное восстановление: при чтении журнала вызывается только `evolve`, без повторных проверок и сетевых вызовов.',
            'Одно ядро и разные хосты: тот же `#![no_std]` `Aggregate` работает в памяти, поверх SQLite/Postgres/Redis (`DurableActors`), в Paxos-кластере (`ClusterAggregate`) и на ESP32.',
            'В асинхронных обработчиках (`Plugin::handle`) Relega сохраняет атомарность: контекст получает неизменяемую ссылку `&S`, а новое состояние фиксируется только при возврате `Ok(Change::Set | SetAndReply)` (полный набор вариантов — `Change::{Pass, Handled, Set, Reply, SetAndReply}`).',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Чистый Aggregate (decide -> evolve) в relega-core',
          lang: 'rust',
          code: `use relega_core::domain::Aggregate;

#[derive(Clone, Default)]
pub struct LedgerAccount {
    pub balance: i64,
    pub frozen: bool,
}

pub enum Cmd { Deposit(i64), Withdraw(i64) }
pub enum Ev { Deposited(i64), Withdrawn(i64) }
pub enum Reject { Frozen, InsufficientFunds, NonPositive }

impl Aggregate for LedgerAccount {
    type Command = Cmd;
    type Event = Ev;
    type Rejection = Reject;

    fn decide(&self, cmd: &Cmd) -> Result<Ev, Reject> {
        if self.frozen { return Err(Reject::Frozen); }
        match *cmd {
            Cmd::Deposit(n) if n > 0 => Ok(Ev::Deposited(n)),
            Cmd::Withdraw(n) if n > 0 && self.balance >= n => Ok(Ev::Withdrawn(n)),
            Cmd::Withdraw(n) if n > 0 => Err(Reject::InsufficientFunds),
            _ => Err(Reject::NonPositive),
        }
    }

    fn evolve(&self, ev: &Ev) -> Self {
        let mut next = self.clone();
        match *ev {
            Ev::Deposited(n) => next.balance += n,
            Ev::Withdrawn(n) => next.balance -= n,
        }
        next
    }
}`,
        },
      ],
      quiz: [
        {
          id: 'q4-1',
          prompt: 'Какая функция вызывается при восстановлении состояния из персистентного журнала или WAL кластера?',
          options: [
            'Снова вызываются `decide` и внешние HTTP-запросы',
            'Только `evolve`, потому что событие уже принято и записано как факт',
            'Только `decide`, а старое событие отбрасывается',
          ],
          correctIndex: 1,
          explanation:
            'Зафиксированное событие остаётся в истории как факт; при восстановлении `evolve` детерминированно собирает состояние без побочных эффектов.',
        },
        {
          id: 'q4-2',
          prompt: 'Когда обновляется состояние актора в асинхронном `Plugin::handle`?',
          options: [
            'Мутируется на месте прямо до вызовов `.await`',
            'Только при возврате `Ok(Change::Set(next))` или `Ok(Change::SetAndReply(next, reply))`',
            'Даже при возврате `Err` или панике',
          ],
          correctIndex: 1,
          explanation:
            '`Actor<S, M>` выдаёт обработчику неизменяемую ссылку `&S` и подменяет состояние только при успешном завершении хода.',
        },
      ],
    },
  },
  {
    num: '05',
    slug: '05-fault-tolerance-quarantine',
    layer: 'runtime',
    lab: 'quarantine',
    docSlug: 'operations',
    en: {
      title: 'Fault Isolation: `PanicPolicy`, `RestartBudget` & Quarantine',
      shortTitle: 'Faults & Quarantine',
      summary:
        'Expected domain `Result` vs unexpected `CatchUnwind` panics, Relega’s flat per-key Quarantine model, and why Relega avoids Erlang/OTP parent-child supervisor trees.',
      duration: '16 min',
      sections: [
        {
          heading: 'Expected Errors vs Unexpected Panics',
          paragraphs: [
            'A core lesson of fault-tolerant actor systems ("let it crash") is separating expected business failures from unexpected bugs. Insufficient funds, invalid input, or a 502 from an upstream gateway are normal domain errors returned as `Result::Err` — they leave the actor healthy and never consume restart budget.',
            'Unexpected panics (index out of bounds, broken assertions) are caught per turn inside `CatchUnwind` middleware so one poison message never brings down the process (note: requires default `panic = "unwind"`, not `panic = "abort"`).',
          ],
        },
        {
          heading: 'Relega’s Per-Key Isolation vs Classic OTP Supervision Trees',
          paragraphs: [
            'Classic Erlang/BEAM OTP organizes long-lived processes into hierarchical supervision trees (`OneForOne`, `OneForAll`, `RestForOne`) connected with bidirectional links and monitors. That fits static service topologies, but in virtual-actor workloads with 100,000 dynamic customer keys, tree cascades and parent-child link traps often kill healthy sibling keys unnecessarily.',
            'Relega deliberately uses flat per-key isolation instead of OTP supervisor trees. Each key gets a configurable `PanicPolicy::{KeepState, ReloadFromLoader, QuarantineImmediately}` paired with a sliding-window `RestartBudget` (default: 3 crashes in 60s). Exceeding the budget closes only that key’s mailbox and places it in Quarantine (`RejectReason::RestartLimit`), while operators inspect the `FlightRecorder` and clear it via `Actors::admin_unquarantine` or `relega-observer` (`U`).',
          ],
          bullets: [
            '`PanicPolicy::KeepState` (default): keeps the last committed `Arc<S>` and charges one slot in `RestartBudget`.',
            '`PanicPolicy::ReloadFromLoader`: forces `Initialize::initialize` to reload authoritative state from storage before the next turn.',
            '`PanicPolicy::QuarantineImmediately`: isolates the key on the very first panic for strict financial invariants.',
            'Important reminder: restarting an in-memory actor never recovers uncommitted RAM state or external side effects — durability requires `DurableHost` (Lesson 07).',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Configuring PanicPolicy, RestartBudget, and operator recovery',
          lang: 'rust',
          code: `use std::time::Duration;
use relega_tokio::{PanicPolicy, Registry};

let actors = Registry::keyed(program, load_from_db, route_key)
    .panic_policy(PanicPolicy::ReloadFromLoader)
    .restart_budget(3, Duration::from_secs(60))
    .start()?;

// After inspecting Flight Recorder & fixing the root cause:
actors.admin_unquarantine(&order_key);`,
        },
      ],
      labTitle: 'Interactive Lab: Relega `PanicPolicy`, `RestartBudget` & Quarantine',
      labIntro:
        'Send normal turns, expected domain `Err`s, and panics under all three `PanicPolicy` modes. Advance the virtual clock (`+25s`) to watch the sliding 60s window clear, or trigger Quarantine and clear it with `admin_unquarantine`.',
      quiz: [
        {
          id: 'q5-1',
          prompt: 'Does returning `Err(DomainError)` from an actor handler consume `RestartBudget`?',
          options: [
            'Yes, after 3 `Err` returns the key is quarantined',
            'No, expected `Result::Err` leaves the actor healthy; only panics caught by `CatchUnwind` consume `RestartBudget`',
            'Only when `PanicPolicy::ReloadFromLoader` is enabled',
          ],
          correctIndex: 1,
          explanation:
            'Domain rejections are expected control flow. `RestartBudget` tracks unexpected crashes/panics to stop crash loops.',
        },
        {
          id: 'q5-2',
          prompt: 'What happens to sibling keys in `relega-tokio` when key `order-042` exceeds its `RestartBudget`?',
          options: [
            'All keys in the shard are restarted (`OneForAll`)',
            'Only `order-042` enters Quarantine (`RejectReason::RestartLimit`); all other keys continue normally',
            'The entire `ActorSystem` shuts down',
          ],
          correctIndex: 1,
          explanation:
            'Relega uses flat per-key virtual-actor isolation instead of hierarchical OTP trees, preventing cascade kills across unrelated customer keys.',
        },
        {
          id: 'q5-3',
          prompt: 'Why must `Cargo.toml` avoid `panic = "abort"` if you rely on actor panic isolation?',
          options: [
            '`panic = "abort"` disables Rust stack unwinding, so `CatchUnwind` cannot intercept the panic and the whole process exits',
            '`panic = "abort"` breaks Tokio timers',
            '`panic = "abort"` slows down mailbox allocation',
          ],
          correctIndex: 0,
          explanation:
            '`std::panic::catch_unwind` only catches panics under `panic = "unwind"`; with `abort`, the OS terminates the entire process immediately.',
        },
      ],
    },
    ru: {
      title: 'Отказоустойчивость: `PanicPolicy`, `RestartBudget` и карантин',
      shortTitle: 'Сбои и карантин',
      summary:
        'Граница между доменным `Result` и паникой в `CatchUnwind`, плоская изоляция ключей Relega и почему вместо деревьев OTP здесь работает карантин.',
      duration: '16 мин',
      sections: [
        {
          heading: 'Ожидаемые ошибки против неожиданных паник',
          paragraphs: [
            'Основной принцип отказоустойчивых акторных систем («пусть падает» / let it crash): разделять ожидаемые бизнес-ошибки и неожиданные баги. Ожидаемые доменные отказы вроде нехватки средств, битого ввода или ответа 502 от внешнего шлюза возвращаются как обычный `Result::Err`: актор остаётся живым и не тратит лимит перезапусков.',
            'Неожиданные паники (выход за границу массива, сломанный assert) перехватывает обёртка `CatchUnwind` внутри хода, так что одно отравленное сообщение не роняет весь процесс. Важное условие: в профиле сборки должен оставаться `panic = "unwind"`, а не `panic = "abort"`.',
          ],
        },
        {
          heading: 'Плоская изоляция Relega против деревьев супервизии OTP',
          paragraphs: [
            'В классическом Erlang/BEAM OTP процессы связывают в иерархические деревья супервизии со стратегиями `OneForOne`, `OneForAll` и `RestForOne` через `link` и `monitor`. Это удобно для фиксированного графа системных служб, но на 100 000 динамических ключей клиентов каскадные перезапуски дерева и ловушки связей родитель-потомок часто останавливают здоровых соседей без необходимости.',
            'В Relega сознательно нет иерархических деревьев супервизии OTP. Вместо них работает плоская изоляция на уровне ключа: политика `PanicPolicy::{KeepState, ReloadFromLoader, QuarantineImmediately}` и скользящее окно `RestartBudget` (по умолчанию 3 паники за 60 секунд). При исчерпании лимита закрывается очередь только проблемного ключа, он уходит в Quarantine (`RejectReason::RestartLimit`), а оператор разбирает `FlightRecorder` и снимает карантин через `Actors::admin_unquarantine` или клавишу `U` в `relega-observer`.',
          ],
          bullets: [
            '`PanicPolicy::KeepState` (по умолчанию): сохраняет последний зафиксированный `Arc<S>` и списывает 1 слот `RestartBudget`.',
            '`PanicPolicy::ReloadFromLoader`: заново загружает состояние через `Initialize::initialize` перед следующим ходом.',
            '`PanicPolicy::QuarantineImmediately`: отправляет ключ в карантин после первой же паники для строгих финансовых инвариантов.',
            'Важная оговорка: перезапуск in-memory актора не восстанавливает незафиксированное состояние в оперативной памяти и не отменяет внешние запросы. Для сохранности данных нужен `DurableHost` (урок 07).',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Настройка PanicPolicy, RestartBudget и снятие карантина',
          lang: 'rust',
          code: `use std::time::Duration;
use relega_tokio::{PanicPolicy, Registry};

let actors = Registry::keyed(program, load_from_db, route_key)
    .panic_policy(PanicPolicy::ReloadFromLoader)
    .restart_budget(3, Duration::from_secs(60))
    .start()?;

// После разбора Flight Recorder и устранения причины:
actors.admin_unquarantine(&order_key);`,
        },
      ],
      labTitle: 'Интерактивная лаборатория: `PanicPolicy`, `RestartBudget` и Quarantine',
      labIntro:
        'Отправляйте обычные ходы, доменные `Err` и паники во всех трёх режимах `PanicPolicy`. Сдвигайте виртуальные часы (`+25s`), чтобы наблюдать 60-секундное скользящее окно, или доведите ключ до Quarantine и снимите карантин через `admin_unquarantine`.',
      quiz: [
        {
          id: 'q5-1',
          prompt: 'Расходует ли доменная ошибка `Err(DomainError)` лимит `RestartBudget`?',
          options: [
            'Да, после трёх `Err` ключ уйдёт в карантин',
            'Нет: ожидаемый `Result::Err` оставляет актор активным, а `RestartBudget` учитывает только паники `CatchUnwind`',
            'Только в режиме `PanicPolicy::ReloadFromLoader`',
          ],
          correctIndex: 1,
          explanation:
            'Доменные отказы относятся к штатной логике. `RestartBudget` ограничивает именно циклы аварийных паник.',
        },
        {
          id: 'q5-2',
          prompt: 'Что происходит с соседними ключами в `relega-tokio`, если `order-042` исчерпал `RestartBudget`?',
          options: [
            'Перезапускаются все акторы в шарде по правилу `OneForAll`',
            'В карантин (`RejectReason::RestartLimit`) уходит только `order-042`, остальные ключи работают без сбоя',
            'Останавливается весь `ActorSystem`',
          ],
          correctIndex: 1,
          explanation:
            'Плоская per-key модель Relega изолирует сбойный ключ и исключает каскадное падение соседних пользователей.',
        },
        {
          id: 'q5-3',
          prompt: 'Почему `panic = "abort"` в `Cargo.toml` ломает изоляцию паник акторов?',
          options: [
            'При `abort` отключается раскрутка стека, `CatchUnwind` не срабатывает и процесс немедленно завершается целиком',
            'При `abort` перестают работать таймеры Tokio',
            'При `abort` увеличивается расход памяти на mailbox',
          ],
          correctIndex: 0,
          explanation:
            '`std::panic::catch_unwind` работает только при `panic = "unwind"`. Режим `abort` сразу убивает весь процесс ОС.',
        },
      ],
    },
  },
];
