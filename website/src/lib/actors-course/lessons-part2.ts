import type { ActorLesson } from './types';

export const ACTORS_LESSONS_PART2: ActorLesson[] = [
  {
    num: '06',
    slug: '06-lifecycle-timers-drain',
    layer: 'runtime',
    docSlug: 'operations',
    en: {
      title: 'Lifecycle, Passivation, Four Time Tiers & Graceful Drain',
      shortTitle: 'Lifecycle & Timers',
      summary:
        'Memory hygiene via `idle_timeout` passivation, `WriteThrough` vs `WriteBehind` commit hooks, Relega’s four time tiers, and ordered `ActorSystem` shutdown.',
      duration: '15 min',
      sections: [
        {
          heading: 'Keeping Memory Bounded with Lifecycle Hooks & Passivation',
          paragraphs: [
            'Virtual actors activate on first message and stay hot while active. Without passivation, RAM grows with every historical user. Relega’s background sweeper evicts idle actors with empty mailboxes after `idle_timeout` (default 30 min), guarded by a per-key passivation gate so a late incoming message never races with `on_evict`.',
            '`ActorLifecycle` hooks let you persist state cleanly: `CommitMode::WriteThrough` (default) calls `on_commit` before committing RAM and rolls back on failure, while `WriteBehind` commits RAM immediately and logs telemetry.',
          ],
        },
        {
          heading: 'Four Tiers of Time & Waits in Relega',
          paragraphs: [
            'Not every delay deserves database persistence, and not every wait can survive only in RAM. Relega offers four explicit tiers so you pay only for the durability you need:',
          ],
          bullets: [
            'Short in-memory `WaitSlot` (`ctx.wait().arm(...)`): non-blocking continuation fenced by monotonic `WaitAttemptId`; cancellable via `Actors::cancel_wait`. Lost on restart.',
            'Keyed in-memory `ActorTimers` (`send_after(timer_key, delay, event)`): re-arming the same key debounces cleanly and auto-cancels on eviction or shutdown.',
            'Durable `ScheduleSpec` (`relega-storage`): `OneShot` or `Every` schedules atomically upserted in Tx 2 with `LatePolicy` and `MissedRunPolicy`; survives crashes.',
            '`DurableMachineRunner` (`durable_flow!` / `#[durable_dialog]`): durable `StepJournal` memoization, `sleep!`, `wait_text!`, and `AwakeableRegistry` with fail-closed `StepBarrier`.',
          ],
          callout: {
            label: 'Graceful Shutdown',
            text: '`ActorSystem::shutdown(grace)` stops accepting new admissions, drains active turns within the grace window, invokes `on_stop` hooks, and reports any unfinished keys via `on_unfinished`.',
          },
        },
      ],
      codeBlocks: [
        {
          title: 'Keyed debounce timer and ordered ActorSystem shutdown',
          lang: 'rust',
          code: `use std::time::Duration;
use relega_tokio::{ActorSystem, CommitMode};

// Re-arming the same timer key automatically replaces the previous timer
timers.send_after("cart-reminder", Duration::from_secs(300), CartEvent::Remind);

// Flat component coordination for health checks and SIGTERM drain
let mut system = ActorSystem::new();
system.register("orders", orders_actors);
system.register("billing", billing_durable);

// On SIGTERM: close intake, drain in-flight turns, run on_stop hooks
let report = system.shutdown(Duration::from_secs(10)).await;`,
        },
      ],
      quiz: [
        {
          id: 'q6-1',
          prompt: 'What happens if `CommitMode::WriteThrough` fails inside `ActorLifecycle::on_commit`?',
          options: [
            'RAM keeps the new state and silently diverges from storage',
            'Relega rolls back the RAM transition and returns `TurnError::CommitHook`',
            'The actor is immediately evicted without error',
          ],
          correctIndex: 1,
          explanation:
            '`WriteThrough` preserves consistency between RAM and the persistence hook by rolling back in-memory state when `on_commit` fails.',
        },
        {
          id: 'q6-2',
          prompt: 'Why is a short in-memory `WaitSlot` fenced by a monotonic `WaitAttemptId`?',
          options: [
            'So a late timeout from an older wait cannot cancel a newer wait armed on the same actor',
            'To persist waits into PostgreSQL automatically',
            'To sort messages alphabetically',
          ],
          correctIndex: 0,
          explanation:
            'Monotonic `WaitAttemptId` fencing prevents stale timer expirations from cancelling a newly armed continuation.',
        },
        {
          id: 'q6-3',
          prompt: 'Which Relega time primitive survives a full process crash and restart?',
          options: [
            '`WaitSlot` (`ctx.wait().arm(...)`)',
            '`ActorTimers::send_after`',
            'Durable `ScheduleSpec` / `DurableMachineRunner` `sleep!`',
          ],
          correctIndex: 2,
          explanation:
            '`WaitSlot` and `ActorTimers` are fast in-memory primitives cleared on eviction or crash; durable schedules and durable flows persist on disk.',
        },
      ],
    },
    ru: {
      title: 'Жизненный цикл, пассивация, четыре уровня времени и drain',
      shortTitle: 'Жизненный цикл и время',
      summary:
        'Очистка памяти через `idle_timeout`, хуки `WriteThrough` и `WriteBehind`, четыре уровня таймеров Relega и упорядоченная остановка `ActorSystem`.',
      duration: '15 мин',
      sections: [
        {
          heading: 'Гигиена памяти: пассивация и хуки жизненного цикла',
          paragraphs: [
            'Виртуальный актор активируется при первом сообщении и живёт в памяти, пока есть трафик. Чтобы оперативная память не росла бесконечно, фоновый сборщик выселяет неактивных акторов с пустым mailbox по `idle_timeout` (по умолчанию 30 минут). Барьер пассивации по ключу не даёт новому сообщению столкнуться с выполняющимся `on_evict`.',
            'Хуки `ActorLifecycle` управляют сохранением: в режиме `CommitMode::WriteThrough` (по умолчанию) ошибка в `on_commit` откатывает изменение в памяти (`TurnError::CommitHook`), а в `WriteBehind` память обновляется сразу с записью телеметрии.',
          ],
        },
        {
          heading: 'Четыре уровня времени и ожиданий в Relega',
          paragraphs: [
            'Не каждое ожидание нужно писать в базу, и не каждый таймер допустимо терять при перезапуске. Relega разделяет четыре явных уровня:',
          ],
          bullets: [
            'Короткий `WaitSlot` в памяти (`ctx.wait().arm(...)`): неблокирующее ожидание с монотонным идентификатором `WaitAttemptId`, снимается через `Actors::cancel_wait`. Не переживает рестарт.',
            'Таймеры по ключу `ActorTimers` (`send_after(timer_key, delay, event)`): повторная установка по тому же ключу заменяет старый таймер (debounce), а при выселении или остановке таймеры автоматически отменяются.',
            'Персистентные `ScheduleSpec` (`relega-storage`): разовые (`OneShot`) и периодические (`Every`) расписания, атомарно сохраняемые в Tx 2 с политиками `LatePolicy` и `MissedRunPolicy`.',
            '`DurableMachineRunner` (`durable_flow!` / `#[durable_dialog]`): журнал шагов `StepJournal`, устойчивые `sleep!`, `wait_text!` и `AwakeableRegistry` с барьером `StepBarrier`.',
          ],
          callout: {
            label: 'Graceful Drain',
            text: '`ActorSystem::shutdown(grace)` закрывает приём новых событий, дожидается активных ходов в пределах таймаута, вызывает `on_stop` и сообщает о незавершённых ключах через `on_unfinished`.',
          },
        },
      ],
      codeBlocks: [
        {
          title: 'Таймер с debounce и упорядоченный shutdown в ActorSystem',
          lang: 'rust',
          code: `use std::time::Duration;
use relega_tokio::{ActorSystem, CommitMode};

// Повторный вызов с тем же timer_key заменяет прошлый таймер
timers.send_after("cart-reminder", Duration::from_secs(300), CartEvent::Remind);

// Единая точка проверки здоровья и остановки по SIGTERM
let mut system = ActorSystem::new();
system.register("orders", orders_actors);
system.register("billing", billing_durable);

// Закрыть вход, дождаться активных ходов, выполнить on_stop
let report = system.shutdown(Duration::from_secs(10)).await;`,
        },
      ],
      quiz: [
        {
          id: 'q6-1',
          prompt: 'Что произойдёт при ошибке внутри `ActorLifecycle::on_commit` в режиме `CommitMode::WriteThrough`?',
          options: [
            'Новое состояние останется в памяти и разойдётся с хранилищем',
            'Relega откатит изменение в памяти и вернёт `TurnError::CommitHook`',
            'Актор тихо удалится без ошибки',
          ],
          correctIndex: 1,
          explanation:
            'Режим `WriteThrough` сохраняет согласованность памяти и хранилища, откатывая RAM при сбое `on_commit`.',
        },
        {
          id: 'q6-2',
          prompt: 'Зачем короткий `WaitSlot` защищён монотонным `WaitAttemptId`?',
          options: [
            'Чтобы запоздавший таймаут прошлого ожидания не отменил новое ожидание того же актора',
            'Чтобы автоматически сохранять ожидания в PostgreSQL',
            'Для алфавитной сортировки очереди',
          ],
          correctIndex: 0,
          explanation:
            'Монотонный идентификатор попытки (`WaitAttemptId`) отсекает устаревшие срабатывания таймеров предыдущих ожиданий.',
        },
        {
          id: 'q6-3',
          prompt: 'Какой примитив времени в Relega переживает падение и перезапуск процесса?',
          options: [
            '`WaitSlot` (`ctx.wait().arm(...)`)',
            '`ActorTimers::send_after`',
            'Персистентный `ScheduleSpec` и `sleep!` в `DurableMachineRunner`',
          ],
          correctIndex: 2,
          explanation:
            '`WaitSlot` и `ActorTimers` живут только в памяти процесса; расписания и шаги `durable_flow!` сохраняются на диске.',
        },
      ],
    },
  },
  {
    num: '07',
    slug: '07-durability-outbox',
    layer: 'storage',
    lab: 'outbox',
    docSlug: 'storage',
    en: {
      title: 'Durability, Two-Tx Turn, Outbox & `Unknown` Effects',
      shortTitle: 'Durability & Outbox',
      summary:
        'Why direct dual-writes always lose or invent jobs, how Relega’s Two-Tx Durable Turn fixes it, and why ambiguous external calls fail closed as `EffectStatus::Unknown`.',
      duration: '18 min',
      sections: [
        {
          heading: 'Why In-Memory Actors and Dual-Writes Are Not Enough',
          paragraphs: [
            'Restarting an in-memory actor loses uncommitted RAM state, and writing to a database plus a message broker in two separate calls fails no matter which order you pick: DB-first crashes leave a silent lost job (even with an idempotency key!), while queue-first crashes emit a ghost job referencing a missing row.',
          ],
        },
        {
          heading: 'Relega’s Two-Tx Durable Turn & Fenced Outbox',
          paragraphs: [
            '`relega-storage` (SQLite WAL, PostgreSQL 17, Redis Lua CAS, and `MemoryDurableHost`) solves dual-write and duplicate delivery with two explicit atomic transactions:',
          ],
          bullets: [
            'Tx 1 (`DurableHost::admit`): deduplicates by `receipt_key` (even when inbox is full; payload conflict returns `DurableError::Conflict`) and atomically inserts `durable_inbox` + `durable_receipts`.',
            'Pure turn execution: runs `Aggregate::decide/evolve` or async `Program`, recording external intents in `OutboxCollector` instead of firing unlogged HTTP calls.',
            'Tx 2 (`complete_turn_guarded`): verifies fenced `(owner_id, owner_epoch)`, `expected_seq`, and `expected_revision`; atomically commits the new state snapshot, cached reply, stream facts, ordered `OutboxSpecs`, and schedules.',
            'Fenced outbox & fail-closed `Unknown`: before external I/O, `claim_next_effect` persists `EffectStatus::Claimed`. If TCP resets before a response, `mark_effect_unknown` blocks dependent effects (`DurableError::BlockedByUnknown`) until an operator verifies the external system and calls `reconcile_unknown` (`ReconcileAction::{ConfirmDelivered, RequeuePending, MarkFailed}`).',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Two-Tx admission, guarded commit, and Unknown reconciliation',
          lang: 'rust',
          code: `use relega_storage::{AdmitRequest, ReconcileAction, TurnCommit};

// Tx 1: idempotent intake keyed by receipt_key
let admit = durable.admit(&AdmitRequest {
    address: "order:1042".into(),
    receipt_key: "webhook:evt_991".into(),
    ..req
})?;

// Tx 2: atomic snapshot + outbox intents fenced by (owner_id, owner_epoch)
durable.complete_turn_guarded(commit, &[], None)?;

// After verifying with the payment gateway that the ambiguous charge succeeded:
durable.reconcile_unknown(
    &effect_id,
    ReconcileAction::ConfirmDelivered,
    true,
)?;`,
        },
      ],
      labTitle: 'Interactive Lab: Dual-Write Crash Matrix & Fenced Outbox',
      labIntro:
        'First move the `SIGKILL` slider across DB-first, Queue-first, and Relega Tx 2 Outbox. Then step through a fenced outbox TCP reset, hit `BlockedByUnknown` on Effect #2, and resolve it with `reconcile_unknown`.',
      quiz: [
        {
          id: 'q7-1',
          prompt: 'Does an idempotency key on the DB table alone solve the DB-first dual-write crash?',
          options: [
            'Yes, retrying the HTTP request will also publish the missing broker job',
            'No: the retry finds the existing DB row, returns the saved ID, and still never publishes the missing job',
            'Only if the queue uses FIFO ordering',
          ],
          correctIndex: 1,
          explanation:
            'Without an atomic outbox inside the same DB transaction, a retried request sees the committed row and short-circuits without enqueueing the lost side effect.',
        },
        {
          id: 'q7-2',
          prompt: 'Why does Relega block dependent outbox effects when Effect #1 enters `EffectStatus::Unknown`?',
          options: [
            'To prevent sending downstream actions (like an email receipt or duplicate charge) before an operator confirms whether Effect #1 succeeded',
            'Because SQLite locks the entire database permanently',
            'To force an automatic blind retry every 10ms',
          ],
          correctIndex: 0,
          explanation:
            'An ambiguous network failure on a non-idempotent call cannot be safely retried blindly. Failing closed protects financial and domain invariants until reconciled.',
        },
        {
          id: 'q7-3',
          prompt: 'What happens if Tx 1 (`DurableHost::admit`) sees the same `receipt_key` with a different payload?',
          options: [
            'It overwrites the old payload silently',
            'It returns `DurableError::Conflict` to flag a buggy or forged duplicate',
            'It enqueues a second copy',
          ],
          correctIndex: 1,
          explanation:
            'Relega validates receipt payload and address integrity, returning `DurableError::Conflict` instead of silently accepting mismatched replays.',
        },
      ],
    },
    ru: {
      title: 'Персистентность, Two-Tx ход, Outbox и `Unknown`-эффекты',
      shortTitle: 'Durable и Outbox',
      summary:
        'Почему прямая двойная запись всегда теряет или плодит задачи, как это закрывает Two-Tx Durable Turn в Relega и зачем `EffectStatus::Unknown` блокирует очередь fail-closed.',
      duration: '18 мин',
      sections: [
        {
          heading: 'Почему одной памяти и двойной записи недостаточно',
          paragraphs: [
            'Перезапуск актора в оперативной памяти стирает незафиксированные данные. А раздельная запись в базу данных и во внешний брокер ломается при любом порядке: при падении после БД теряется задача в брокере (и ключ идемпотентности не спасёт, потому что повтор вернёт старую строку из БД), а при падении после очереди воркер получает задачу-призрак без записи в базе.',
          ],
        },
        {
          heading: 'Двухтранзакционный ход Relega и Fenced Outbox',
          paragraphs: [
            'Крейт `relega-storage` (SQLite WAL, PostgreSQL 17, Redis Lua CAS и `MemoryDurableHost`) закрывает проблему двумя атомарными транзакциями:',
          ],
          bullets: [
            'Tx 1 (`DurableHost::admit`): дедупликация по `receipt_key` (работает даже при полном inbox; расхождение payload даёт `DurableError::Conflict`) и атомарная запись в `durable_inbox` + `durable_receipts`.',
            'Выполнение хода: чистый `Aggregate::decide/evolve` или async `Program` складывают намерения в `OutboxCollector` вместо немедленных сетевых вызовов.',
            'Tx 2 (`complete_turn_guarded`): проверка эпохи `(owner_id, owner_epoch)`, `expected_seq` и `expected_revision`; атомарный коммит снимка состояния, кэша ответа, фактов стрима, записей `OutboxSpecs` и расписаний.',
            'Fenced outbox и fail-closed `Unknown`: перед сетевым вызовом `claim_next_effect` фиксирует `EffectStatus::Claimed`. При обрыве TCP `mark_effect_unknown` переводит эффект в `EffectStatus::Unknown` и блокирует зависимые эффекты (`DurableError::BlockedByUnknown`), пока оператор не сверит внешний сервис и не вызовет `reconcile_unknown` (`ReconcileAction::{ConfirmDelivered, RequeuePending, MarkFailed}`).',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Приём Tx 1, защищённый коммит Tx 2 и Reconcile для Unknown',
          lang: 'rust',
          code: `use relega_storage::{AdmitRequest, ReconcileAction, TurnCommit};

// Tx 1: идемпотентный приём по receipt_key
let admit = durable.admit(&AdmitRequest {
    address: "order:1042".into(),
    receipt_key: "webhook:evt_991".into(),
    ..req
})?;

// Tx 2: атомарный снимок состояния + outbox под защитой (owner_id, owner_epoch)
durable.complete_turn_guarded(commit, &[], None)?;

// После проверки в платёжном шлюзе, что спорное списание прошло:
durable.reconcile_unknown(
    &effect_id,
    ReconcileAction::ConfirmDelivered,
    true,
)?;`,
        },
      ],
      labTitle: 'Интерактивная лаборатория: сбой двойной записи и Fenced Outbox',
      labIntro:
        'Сначала сдвиньте ползунок `SIGKILL` в режимах «Сначала БД», «Сначала очередь» и Relega Tx 2 Outbox. Затем проведите эффект #1 через обрыв TCP в статус `Unknown`, проверьте блокировку `BlockedByUnknown` на #2 и снимите её через `reconcile_unknown`.',
      quiz: [
        {
          id: 'q7-1',
          prompt: 'Спасёт ли ключ идемпотентности в таблице БД от потери задачи при схеме «Сначала БД, потом очередь»?',
          options: [
            'Да, повторный запрос клиента отправит потерянную задачу в очередь',
            'Нет: повтор увидит готовую строку в БД, вернёт старый ID и так и не положит задачу в очередь',
            'Только при FIFO-очереди брокера',
          ],
          correctIndex: 1,
          explanation:
            'Пока запись в БД и запись намерения в outbox не объединены в одну транзакцию, повтор по ключу идемпотентности не восстанавливает потерянный эффект.',
        },
        {
          id: 'q7-2',
          prompt: 'Зачем Relega блокирует последующие эффекты адреса при переходе эффекта #1 в `EffectStatus::Unknown`?',
          options: [
            'Чтобы не отправить зависимое действие (например, чек или повторное списание), пока статус #1 не подтверждён вручную',
            'Потому что SQLite блокирует базу навсегда',
            'Чтобы включить слепой повтор каждые 10 мс',
          ],
          correctIndex: 0,
          explanation:
            'При неопределённом сетевом сбое неидемпотентного вызова слепой повтор опасен двойным списанием. Блокировка fail-closed хранит порядок до сверки оператором.',
        },
        {
          id: 'q7-3',
          prompt: 'Что вернёт Tx 1 (`DurableHost::admit`), если пришёл тот же `receipt_key`, но с другим payload?',
          options: [
            'Тихо перезапишет старый payload',
            'Вернёт `DurableError::Conflict`, сигнализируя о несовпадении повтора',
            'Поставит второе сообщение в очередь',
          ],
          correctIndex: 1,
          explanation:
            'Relega проверяет совпадение адреса и тела сообщения для повторного `receipt_key` и отбрасывает конфликтные дубликаты через `DurableError::Conflict`.',
        },
      ],
    },
  },
  {
    num: '08',
    slug: '08-virtual-actors-sharding',
    layer: 'cluster',
    lab: 'hashring',
    docSlug: 'cluster',
    en: {
      title: 'Virtual Actors, Sharding & Consistent Placement',
      shortTitle: 'Sharding & Hash Ring',
      summary:
        'Scaling beyond one machine: why modulo hashing breaks on cluster resize, how Consistent Hash Rings and Relega’s SHA-256 HRW placement bound key movement, and the bridge to Paxos consensus.',
      duration: '15 min',
      sections: [
        {
          heading: 'Why Modulo Routing Collapses When Nodes Join',
          paragraphs: [
            'A single actor processes one turn at a time, and a single host has finite CPU and RAM. Scaling horizontally means mapping each actor key to a shard and a live cluster node. If you route directly with `hash(key) % node_count`, adding a 5th node to a 4-node cluster remaps roughly 80% of all keys — triggering massive cache misses and handoff storms between healthy nodes.',
          ],
        },
        {
          heading: 'Two-Level Placement: Fixed Shards + Consistent Ring / HRW',
          paragraphs: [
            'Distributed actor systems separate logical sharding from physical host placement. At layer 1, keys map to a fixed number of logical shards (for example, Relega computes `SHA256("shard\\0" + key)[0]` via `shard_for_key` into 256 logical shards — the divisor never changes). At layer 2, a Consistent Hash Ring with virtual nodes or Highest Random Weight (HRW) rendezvous hashing (`rank_candidates`) assigns each shard or key to a live node so adding a node moves only ~1/N keys directly to the newcomer.',
            'In `relega-cluster-net`, SWIM membership tracks `Alive` / `Suspect` / `Draining` / `Dead` peers while shard ownership and fencing epochs live inside a Multi-Paxos replicated log (`relega-cluster`) — the exact topic of Course 02 (Distributed Systems).',
          ],
          callout: {
            label: 'Bridge to Course 02',
            text: 'Placement decides where an actor SHOULD run; consensus (Multi-Paxos + fencing epochs) guarantees that two partitioned nodes never execute the same actor simultaneously.',
          },
        },
      ],
      codeBlocks: [
        {
          title: 'Deterministic shard and HRW placement in relega-cluster-net',
          lang: 'rust',
          code: `use relega_cluster_net::{rank_candidates, shard_for_key};

// Layer 1: stable 0..255 logical shard (never changes when nodes join/leave)
let shard: u8 = shard_for_key("order:1042");

// Layer 2: deterministic SHA-256 HRW ranking across Alive/Suspect peers
// Automatically excludes Draining, Dead, and zero-capacity nodes
let candidates = rank_candidates("order:1042", &membership.snapshot(), None);
let primary_owner = candidates.first();`,
        },
      ],
      labTitle: 'Interactive Lab: Consistent Hash Ring vs Modulo',
      labIntro:
        'Add or remove nodes (2..8) and sweep virtual nodes from 1 to 150. Watch balance improve with more vnodes and compare the exact percentage of keys migrated on Hash Ring (~1/N) vs Modulo (~80%).',
      quiz: [
        {
          id: 'q8-1',
          prompt: 'When adding a 5th node to a 4-node Consistent Hash Ring, which keys move?',
          options: [
            'About 80% of keys shuffle across all 5 nodes',
            'Only ~20% (~1/5) of keys move, and they move strictly to the new node',
            'Zero keys move until manual compaction',
          ],
          correctIndex: 1,
          explanation:
            'A Consistent Hash Ring only steals slices adjacent to the new node’s virtual points; healthy nodes never swap keys with each other.',
        },
        {
          id: 'q8-2',
          prompt: 'Why are virtual nodes (vnodes) necessary on a hash ring?',
          options: [
            'With 1 point per host, random hash spacing creates severe skew; multiple vnodes smooth key distribution',
            'To bypass TCP sockets',
            'To allow duplicate keys on two nodes simultaneously',
          ],
          correctIndex: 0,
          explanation:
            'One ring position per node can leave one host with 3× the load of another. Spreading 20–150 virtual points per host narrows variance dramatically.',
        },
        {
          id: 'q8-3',
          prompt: 'Is consistent hashing alone sufficient to guarantee single-owner execution during a network partition?',
          options: [
            'Yes, hash functions prevent split-brain',
            'No: partitioned sides see different peer lists; you still need consensus and fencing epochs to prevent dual execution',
            'Yes, if `vnodes >= 100`',
          ],
          correctIndex: 1,
          explanation:
            'Placement is a routing hint. Single-owner safety under partitions requires majority quorum and monotonic fencing epochs (`relega-cluster`).',
        },
      ],
    },
    ru: {
      title: 'Виртуальные акторы, шардирование и согласованное размещение',
      shortTitle: 'Шардирование и Hash Ring',
      summary:
        'Масштабирование за пределы одной машины: почему `hash % N` ломается при росте кластера, как Consistent Hash Ring и SHA-256 HRW в Relega удерживают переезд ключей в пределах ~1/N.',
      duration: '15 мин',
      sections: [
        {
          heading: 'Почему деление по модулю ломает кластер при ресайзе',
          paragraphs: [
            'Один актор выполняет ходы последовательно, а один сервер ограничен CPU и памятью. Для горизонтального роста ключи раскладываются по шардам и живым узлам. Если маршрутизировать напрямую через `hash(key) % N`, добавление пятой машины к четырём заставит переехать около 80% всех ключей, вызывая лавину миграций между здоровыми серверами.',
          ],
        },
        {
          heading: 'Двухуровневое размещение: фиксированные шарды + кольцо / HRW',
          paragraphs: [
            'Распределённые акторные системы разделяют логические шарды и физические хосты. На первом уровне ключ попадает в фиксированное число шардов (в Relega функция `shard_for_key` вычисляет `SHA256("shard\\0" + key)[0]` и даёт 256 стабильных шардов, делитель не меняется). На втором уровне Consistent Hash Ring с виртуальными точками или алгоритм HRW (`rank_candidates`) распределяет шарды по живым узлам так, чтобы при добавлении машины переезжала только доля ~1/N прямо на новый узел.',
            'В `relega-cluster-net` протокол SWIM отслеживает состояние пиров (`Alive` / `Suspect` / `Draining` / `Dead`), а строгое владение ключами и эпохи (fencing) фиксируются в Multi-Paxos журнале (`relega-cluster`). Подробно консенсус разбирается во втором курсе («Распределённые системы»).',
          ],
          callout: {
            label: 'Мостик к курсу 02',
            text: 'Размещение отвечает на вопрос, где актор ДОЛЖЕН работать; консенсус (Multi-Paxos + эпохи владения) гарантирует, что при сетевом разрыве два узла не запустят один ключ одновременно.',
          },
        },
      ],
      codeBlocks: [
        {
          title: 'Детерминированный шард и HRW-выбор узла в relega-cluster-net',
          lang: 'rust',
          code: `use relega_cluster_net::{rank_candidates, shard_for_key};

// Уровень 1: стабильный логический шард 0..255 (не зависит от числа машин)
let shard: u8 = shard_for_key("order:1042");

// Уровень 2: SHA-256 HRW-ранжирование по живым пирам SWIM
// Автоматически исключает Draining, Dead и узлы с free_capacity == 0
let candidates = rank_candidates("order:1042", &membership.snapshot(), None);
let primary_owner = candidates.first();`,
        },
      ],
      labTitle: 'Интерактивная лаборатория: Consistent Hash Ring против Modulo',
      labIntro:
        'Добавляйте и убирайте узлы (2..8) и двигайте число виртуальных точек от 1 до 150. Посмотрите, как выравнивается нагрузка и сколько ключей переезжает на Hash Ring (~1/N) против Modulo (~80%).',
      quiz: [
        {
          id: 'q8-1',
          prompt: 'Какие ключи переезжают при добавлении 5-го узла на Consistent Hash Ring из 4 узлов?',
          options: [
            'Около 80% ключей перемешиваются между всеми 5 узлами',
            'Около 20% (~1/5) ключей, и все они переходят строго на новый узел',
            'Ни один ключ не переезжает до ручной компакции',
          ],
          correctIndex: 1,
          explanation:
            'На кольце новый узел забирает только соседние дуги у текущих машин; старые узлы не перекидывают ключи друг другу.',
        },
        {
          id: 'q8-2',
          prompt: 'Зачем на хеш-кольце нужны виртуальные точки (vnodes)?',
          options: [
            'При 1 точке на хост случайные интервалы дают сильный перекос; десятки vnodes сглаживают распределение',
            'Чтобы обойти TCP-сокеты',
            'Чтобы держать копию одного ключа сразу на двух машинах',
          ],
          correctIndex: 0,
          explanation:
            'С одной точкой на сервер одна машина может получить втрое больше ключей. Разбиение на 20–150 виртуальных дуг выравнивает доли.',
        },
        {
          id: 'q8-3',
          prompt: 'Достаточно ли одного хеш-кольца, чтобы исключить одновременный запуск актора при разрыве сети?',
          options: [
            'Да, хеш-функция исключает split-brain',
            'Нет: по разные стороны разрыва списки пиров различаются, поэтому нужны кворум консенсуса и монотонные эпохи владения',
            'Да, если `vnodes >= 100`',
          ],
          correctIndex: 1,
          explanation:
            'Хеш-кольцо и HRW подсказывают размещение, но безопасность единственного владельца при партиции даёт только кворум и fencing (`relega-cluster`).',
        },
      ],
    },
  },
  {
    num: '09',
    slug: '09-pitfalls-and-testing',
    layer: 'runtime',
    docSlug: 'testing',
    en: {
      title: 'Actor Pitfalls & Deterministic Testing Without `sleep`',
      shortTitle: 'Pitfalls & Testing',
      summary:
        'Five production actor footguns (blocking workers, self-ask deadlocks, timeout != cancel, `!Send` guards, `HopLimit`) and `sleep`-free testing with `relega-testing`.',
      duration: '15 min',
      sections: [
        {
          heading: 'Five Classic Actor Pitfalls in Rust',
          paragraphs: [
            'Most actor bugs come not from syntax, but from violating the mailbox execution contract:',
          ],
          bullets: [
            'Blocking a Tokio worker thread: running `std::thread::sleep` or heavy sync crypto inside a handler starves every other actor sharing that worker pool. Offload to `spawn_blocking` and `try_tell` the result back.',
            'Self-ask and cyclic A -> B -> A deadlocks: waiting synchronously on your own mailbox freezes the actor. Relega catches direct self-calls with `AskError::SelfDeadlock` and bounds transitive chains with `RejectReason::HopLimit` (default 16).',
            'Timeout does NOT cancel queued work: if a caller’s `ask` times out after 50ms, the queued message still executes later when its turn arrives. Make side effects idempotent.',
            'Holding `!Send` values across `.await`: keeping a `std::sync::MutexGuard` across `.await` breaks `Future: Send`. Either drop the guard first or keep state inside the actor where no lock is needed.',
            'Flaky tests built on `tokio::time::sleep`: sleeps make CI slow and nondeterministic across loaded runners.',
          ],
        },
        {
          heading: 'Zero-`sleep` Deterministic Testing in `relega-testing`',
          paragraphs: [
            'Relega ships dedicated offline harnesses so every concurrency edge case is reproducible in milliseconds: `conversation()` drives your real `Program` against a `MockClient`; `rig()` spins up a real `Registry` with `Gate` barriers to pin exact async interleavings; `MemoryDurableHost` + `ManualClock` tests timeouts, leases, and `Unknown` effects deterministically; and `relega_cluster::sim::Network` tests Multi-Paxos partitions on a virtual clock.',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Deterministic concurrency test with Gate and ManualClock (zero sleep)',
          lang: 'rust',
          code: `use std::time::Duration;
use relega_storage::{ManualClock, MemoryDurableHost};
use relega_testing::Gate;

#[tokio::test]
async fn queued_turn_waits_for_in_flight_without_sleep() {
    let gate = Gate::new();
    let clock = ManualClock::new(1_000);
    let durable = MemoryDurableHost::new(clock.clone());

    // Pin turn #1 deterministically at an exact .await point:
    let entered = gate.wait_until_entered();
    // Submit turn #1 & turn #2, assert #2 stays queued, then release:
    entered.await;
    gate.release_all();
    clock.advance(Duration::from_secs(60)); // deterministic window/TTL expiry
}`,
        },
      ],
      quiz: [
        {
          id: 'q9-1',
          prompt: 'Caller A sends `ask(timeout = 50ms)` to a busy actor B, and the timeout fires. What happens to the message sitting in B’s mailbox?',
          options: [
            'The runtime removes it from B’s mailbox automatically',
            'It remains queued and still runs when B reaches it, dropping the reply on the closed channel',
            'Actor B panics and enters Quarantine',
          ],
          correctIndex: 1,
          explanation:
            'A caller-side timeout only stops waiting for the reply; the already-enqueued turn still executes unless explicitly guarded or idempotent.',
        },
        {
          id: 'q9-2',
          prompt: 'How does Relega protect against an actor calling `ask` on itself or looping A -> B -> C -> ... indefinitely?',
          options: [
            '`AskError::SelfDeadlock` catches direct self-ask, and `RejectReason::HopLimit` (default 16) caps nested forwarding chains',
            'It spawns a second copy of the actor',
            'It converts `ask` into `DropOldest`',
          ],
          correctIndex: 0,
          explanation:
            '`SelfHandle` tracks current actor execution and hop depth to fail fast with `AskError::SelfDeadlock` or `RejectReason::HopLimit`.',
        },
        {
          id: 'q9-3',
          prompt: 'What should replace `tokio::time::sleep(Duration::from_millis(50))` in actor concurrency tests?',
          options: [
            'Longer sleeps (`500ms`)',
            'Explicit synchronization barriers (`relega_testing::Gate` / `oneshot`) and virtual time (`ManualClock`)',
            'Global static counters in a busy loop',
          ],
          correctIndex: 1,
          explanation:
            'Explicit `Gate` barriers and `ManualClock` make interleavings 100% deterministic and orders of magnitude faster.',
        },
      ],
    },
    ru: {
      title: 'Грабли акторов и детерминированные тесты без `sleep`',
      shortTitle: 'Грабли и тестирование',
      summary:
        'Пять частых ошибок в продакшене (блокировка воркера, self-ask дедлок, таймаут без отмены, `!Send` через `.await`, `HopLimit`) и тесты на `Gate` и `ManualClock` без `sleep`.',
      duration: '15 мин',
      sections: [
        {
          heading: 'Пять классических граблей акторов на Rust',
          paragraphs: [
            'Большинство аварий с акторами связаны не с синтаксисом, а с нарушением контракта очереди и планировщика:',
          ],
          bullets: [
            'Блокировка потока Tokio: `std::thread::sleep` или тяжёлый синхронный расчёт внутри обработчика замораживает всех акторов на этом пуле воркеров. Выносите тяжёлую работу в `spawn_blocking` и возвращайте результат через `try_tell`.',
            'Дедлоки self-ask и циклы A -> B -> A: синхронное ожидание ответа от самого себя вешает очередь. Relega ловит прямой вызов через `AskError::SelfDeadlock` и обрубает длинные цепочки пересылок через `RejectReason::HopLimit` (по умолчанию 16).',
            'Таймаут не отменяет ход в очереди: если `ask` у клиента оборвался через 50 мс, сообщение уже лежит в mailbox и всё равно выполнится позже. Делайте побочные эффекты идемпотентными.',
            'Удержание `!Send` через `.await`: перенос `std::sync::MutexGuard` через точку ожидания нарушает `Future: Send`. Освобождайте блокировку заранее или храните данные прямо в состоянии актора без мьютекса.',
            'Хрупкие тесты на `tokio::time::sleep`: искусственные паузы замедляют CI и заставляют тесты случайно падать под нагрузкой.',
          ],
        },
        {
          heading: 'Детерминированные тесты без `sleep` в `relega-testing`',
          paragraphs: [
            'В Relega встроены офлайн-стенды для быстрой воспроизводимой проверки: `conversation()` прогоняет реальный `Program` с `MockClient`; `rig()` поднимает настоящий `Registry` с барьерами `Gate` для точного воспроизведения чередования задач (interleavings); `MemoryDurableHost` + `ManualClock` проверяет таймауты, аренды (leases) и `Unknown`-эффекты по виртуальным часам; `relega_cluster::sim::Network` тестирует партиции Multi-Paxos.',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Детерминированный тест с Gate и ManualClock без sleep',
          lang: 'rust',
          code: `use std::time::Duration;
use relega_storage::{ManualClock, MemoryDurableHost};
use relega_testing::Gate;

#[tokio::test]
async fn queued_turn_waits_for_in_flight_without_sleep() {
    let gate = Gate::new();
    let clock = ManualClock::new(1_000);
    let durable = MemoryDurableHost::new(clock.clone());

    // Фиксируем ход #1 в точной точке .await без гонок по времени:
    let entered = gate.wait_until_entered();
    // Отправляем #1 и #2, проверяем очередь #2, затем отпускаем барьер:
    entered.await;
    gate.release_all();
    clock.advance(Duration::from_secs(60)); // детерминированный сдвиг окна/TTL
}`,
        },
      ],
      quiz: [
        {
          id: 'q9-1',
          prompt: 'Клиент A вызвал `ask` с таймаутом 50 мс к занятому актору B, и таймаут сработал. Что случится с сообщением в очереди B?',
          options: [
            'Рантайм автоматически удалит его из очереди B',
            'Сообщение останется в mailbox и выполнится, когда дойдёт очередь, а ответ уйдёт в закрытый канал',
            'Актор B запаникует и уйдёт в карантин',
          ],
          correctIndex: 1,
          explanation:
            'Таймаут на стороне вызывающего лишь прекращает ожидание ответа; принятый ход всё равно отработает.',
        },
        {
          id: 'q9-2',
          prompt: 'Как Relega защищает от вызова `ask` на самого себя и бесконечных цепочек A -> B -> C?',
          options: [
            '`AskError::SelfDeadlock` ловит прямой self-ask, а `RejectReason::HopLimit` (по умолчанию 16) ограничивает глубину пересылок',
            'Создаёт вторую копию актора на лету',
            'Переключает политику на `DropOldest`',
          ],
          correctIndex: 0,
          explanation:
            '`SelfHandle` отслеживает активный ключ и счётчик переходов, возвращая `AskError::SelfDeadlock` или `RejectReason::HopLimit` сразу вместо вечного зависания.',
        },
        {
          id: 'q9-3',
          prompt: 'Чем заменить `tokio::time::sleep(Duration::from_millis(50))` в тестах конкурентных акторов?',
          options: [
            'Более длинным `sleep` (`500ms`)',
            'Явными барьерами синхронизации (`relega_testing::Gate` / `oneshot`) и виртуальным временем `ManualClock`',
            'Глобальным циклом ожидания в отдельном потоке',
          ],
          correctIndex: 1,
          explanation:
            'Барьеры `Gate` и `ManualClock` делают чередование задач на 100% воспроизводимым, а сами тесты проходят за миллисекунды.',
        },
      ],
    },
  },
  {
    num: '10',
    slug: '10-when-not-actors',
    layer: 'core',
    lab: 'matrix',
    docSlug: 'architecture',
    en: {
      title: 'When NOT to Use Actors: Trade-Offs & Ecosystem',
      shortTitle: 'When NOT to Use Actors',
      summary:
        'Honest trade-offs across Actors, STM, Go-CSP channels, and `Arc<RwLock>`, BEAM vs Rust async scheduling, and where Relega fits alongside raw `mpsc`, `ractor`, `kameo`, and `actix`.',
      duration: '14 min',
      sections: [
        {
          heading: 'Actors Are Not a Silver Bullet',
          paragraphs: [
            'Every concurrency model optimizes one axis at the expense of another. Actors excel at keyed stateful entities, fault isolation, durable workflows, and cross-node distribution — and perform poorly on read-heavy shared caches (a mailbox serializes pure reads), stateless data pipelines (channels/`Stream` fit cleaner), CPU fan-out (use Rayon), and multi-entity in-memory atomic swaps (STM or a single database transaction wins).',
          ],
        },
        {
          heading: 'BEAM Preemption vs Rust Cooperative Async',
          paragraphs: [
            'On the Erlang BEAM VM, processes are preempted every ~4,000 reductions with per-process heaps and GC, so a tight CPU loop cannot starve other processes. Rust’s Tokio runtime uses cooperative scheduling at `.await` points: lower memory overhead, static type safety, and native SIMD speed, at the cost of disciplining CPU work via `spawn_blocking`.',
          ],
          bullets: [
            'Raw `mpsc` + `tokio::spawn`: fine for 1–2 internal background workers where you own the shutdown token.',
            '`ractor` / `kameo` / `actix`: general in-process Rust actor libraries (with OTP-inspired links or Tokio tasks per actor).',
            'Relega: `#![no_std]` pure `Aggregate` core (`decide -> evolve`) + virtual-actor `Registry` (0 idle tasks) + Two-Tx `DurableHost` + Multi-Paxos `relega-cluster` + live `relega-observer` TUI.',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Quick rule of thumb in Rust',
          lang: 'rust',
          code: `// 99% reads, rare config reload -> ArcSwap / Arc<RwLock<Config>>
// Stateless batch pipeline       -> tokio::sync::mpsc / Stream / rayon
// Keyed stateful entity, durable outbox, dialog/agent, or cluster handoff:
// -> Relega Aggregate + Registry / DurableActors / ClusterNode`,
        },
      ],
      labTitle: 'Interactive Lab: 8-Axis Concurrency Model Matrix',
      labIntro:
        'Select each engineering workload to inspect the recommended model and honest strengths/weaknesses across all four concurrency primitives.',
      quiz: [
        {
          id: 'q10-1',
          prompt: 'Which workload is a poor fit for an actor mailbox?',
          options: [
            'Per-user multi-step checkout & payment outbox',
            'An in-memory lookup dictionary serving 99% concurrent reads and rare reloads',
            'A cluster-sharded chat session with idle passivation',
          ],
          correctIndex: 1,
          explanation:
            'Routing concurrent pure reads through one actor mailbox unnecessarily serializes them; `Arc<RwLock>` or `ArcSwap` allows full read parallelism.',
        },
        {
          id: 'q10-2',
          prompt: 'How does Tokio scheduling differ from Erlang BEAM scheduling when a handler runs a tight CPU loop without `.await`?',
          options: [
            'Tokio preempts the task after 4,000 instructions just like BEAM',
            'Tokio is cooperative (yields at `.await`), so a tight CPU loop starves its worker thread until offloaded to `spawn_blocking`',
            'BEAM blocks all OS threads on a CPU loop',
          ],
          correctIndex: 1,
          explanation:
            'BEAM preempts processes by reduction count; Tokio relies on cooperative `.await` yield points, so CPU-heavy work belongs in `spawn_blocking`.',
        },
      ],
    },
    ru: {
      title: 'Когда акторы НЕ нужны: компромиссы и экосистема',
      shortTitle: 'Когда акторы НЕ нужны',
      summary:
        'Сравнение Actors, STM, Go-CSP и `Arc<RwLock>`, разница планировщиков BEAM и Tokio и место Relega рядом с `mpsc`, `ractor`, `kameo` и `actix`.',
      duration: '14 мин',
      sections: [
        {
          heading: 'Акторы не подходят под любую задачу',
          paragraphs: [
            'Каждая модель конкурентности выигрывает по одному параметру ценой другого. Акторы сильны в задачах со stateful-сущностями по ключу, изоляцией сбоев, durable-эффектами и кластерной миграцией. Но они проигрывают на справочниках с 99% чтений (очередь сериализует даже чтения), линейных ETL-конвейерах (там чище каналы и `Stream`), CPU-расчётах (нужен Rayon) и многообъектных атомарных обменах в памяти одного процесса (STM или транзакция БД).',
          ],
        },
        {
          heading: 'Вытеснение в BEAM против кооперативного async в Rust',
          paragraphs: [
            'Виртуальная машина BEAM вытесняет процесс примерно каждые 4000 редукций и держит отдельную кучу и GC на процесс, поэтому бесконечный цикл не подвешивает соседей. В Tokio планирование кооперативное и переключается на `.await`: меньше накладных расходов и строгая статическая типизация, но тяжёлый CPU-код обязан уходить в `spawn_blocking`.',
          ],
          bullets: [
            'Голый `mpsc` + `tokio::spawn`: годится для пары внутренних фоновых воркеров с ручной отменой.',
            '`ractor` / `kameo` / `actix`: общие in-process библиотеки акторов в Rust (OTP-ссылки или выделенные задачи Tokio).',
            'Relega: чистое `#![no_std]` ядро `Aggregate` (`decide -> evolve`) + виртуальный `Registry` (0 задач в простое) + Two-Tx `DurableHost` + Multi-Paxos `relega-cluster` + живой TUI `relega-observer`.',
          ],
        },
      ],
      codeBlocks: [
        {
          title: 'Быстрое правило выбора примитива в Rust',
          lang: 'rust',
          code: `// 99% чтений, редкое обновление конфига -> ArcSwap / Arc<RwLock<Config>>
// Конвейер преобразований без состояния -> tokio::sync::mpsc / Stream / rayon
// Stateful-сущность по ключу, outbox, диалоги, агенты или кластер:
// -> Relega Aggregate + Registry / DurableActors / ClusterNode`,
        },
      ],
      labTitle: 'Интерактивная лаборатория: матрица моделей конкурентности (8 осей)',
      labIntro:
        'Переключайте инженерные сценарии сверху, чтобы увидеть рекомендованную модель и сравнить сильные и слабые стороны всех четырёх подходов.',
      quiz: [
        {
          id: 'q10-1',
          prompt: 'Какая задача плохо ложится на почтовый ящик актора?',
          options: [
            'Пошаговое оформление заказа по ключу клиента с outbox',
            'Справочник в памяти с 99% параллельных чтений и редким обновлением',
            'Шардированная сессия чата с выселением по простою',
          ],
          correctIndex: 1,
          explanation:
            'Актор поставит параллельные чтения в одну последовательную очередь. Для read-heavy кэша быстрее и проще `Arc<RwLock>` или `ArcSwap`.',
        },
        {
          id: 'q10-2',
          prompt: 'Чем планировщик Tokio отличается от BEAM при долгом CPU-цикле без `.await`?',
          options: [
            'Tokio вытесняет задачу через 4000 инструкций так же, как BEAM',
            'Tokio кооперативный и переключается на `.await`, поэтому CPU-цикл блокирует воркер без `spawn_blocking`',
            'BEAM замораживает все потоки ОС при CPU-цикле',
          ],
          correctIndex: 1,
          explanation:
            'BEAM вытесняет процессы по счётчику редукций, а Tokio требует кооперативных точек `.await` или выноса вычислений в `spawn_blocking`.',
        },
      ],
    },
  },
];
