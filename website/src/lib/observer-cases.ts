import type { Locale } from './site';

export interface ObserverGoalCopy {
  id: string;
  label: string;
}

export interface ObserverRootCauseQuiz {
  prompt: string;
  options: string[];
  correctIndex: number;
  explanation: string;
}

export interface ObserverCaseCopy {
  title: string;
  shortTitle: string;
  family: string;
  brief: string;
  goals: ObserverGoalCopy[];
  hints: string[];
  hotkeys: Array<{ key: string; desc: string }>;
  rootCause?: ObserverRootCauseQuiz;
}

export interface ObserverCaseSpec {
  id: string;
  num: string;
  isSandbox?: boolean;
  en: ObserverCaseCopy;
  ru: ObserverCaseCopy;
}

export const OBSERVER_CASES: ObserverCaseSpec[] = [
  {
    id: '01-orientation',
    num: '01',
    en: {
      title: 'Fleet Orientation, Multi-Node Hub & Command Palette',
      shortTitle: 'Fleet Orientation',
      family: 'Navigation',
      brief:
        'Three cluster nodes (`node-1`, `node-2`, `node-3`) are online in `relega-observer`. Tour the fleet from `0:Hub`, switch active nodes with `[ / ]`, inspect active alerts on `1:Overview`, and jump to `2:Actors` using the fuzzy Command Palette (`Ctrl+P` or `:`).',
      goals: [
        { id: 'switch_node', label: 'Switch active node using `[ / ]` or Hub node list' },
        { id: 'visit_overview', label: 'Open `1:Overview` and inspect live KPIs & alerts' },
        { id: 'use_palette', label: 'Open Command Palette (`Ctrl+P` or `:`) and jump to `2:Actors`' },
      ],
      hints: [
        'Press `]` to switch from `node-1` to `node-2` (or click a node row on `0:Hub`).',
        'Press `1` to open `1:Overview`, then press `Ctrl+P` (or `:`) and type `"actors"` + `Enter`.',
      ],
      hotkeys: [
        { key: '0..8', desc: 'Switch screens' },
        { key: '[ / ]', desc: 'Previous / next node' },
        { key: 'Ctrl+P / :', desc: 'Command Palette' },
        { key: 'Tab', desc: 'Cycle focused pane' },
        { key: '?', desc: 'Shortcut help modal' },
      ],
    },
    ru: {
      title: 'Обзор узлов кластера, Multi-Node Hub и палитра команд',
      shortTitle: 'Обзор узлов',
      family: 'Навигация',
      brief:
        'В `relega-observer` подключены три узла кластера (`node-1`, `node-2`, `node-3`). Осмотрите узлы из `0:Hub`, переключите активный узел клавишами `[ / ]`, изучите алерты на `1:Overview` и перейдите на `2:Actors` через палитру команд (`Ctrl+P` или `:`).',
      goals: [
        { id: 'switch_node', label: 'Переключить активный узел (`[ / ]` или клик в Hub)' },
        { id: 'visit_overview', label: 'Открыть `1:Overview` и просмотреть KPI с алертами' },
        { id: 'use_palette', label: 'Открыть палитру команд (`Ctrl+P` или `:`) и перейти на `2:Actors`' },
      ],
      hints: [
        'Нажмите `]`, чтобы переключиться с `node-1` на `node-2` (или кликните строку узла на экране `0:Hub`).',
        'Нажмите `1` для `1:Overview`, затем `Ctrl+P` (или `:`), введите `actors` и нажмите `Enter`.',
      ],
      hotkeys: [
        { key: '0..8', desc: 'Переключение экранов' },
        { key: '[ / ]', desc: 'Смена узла' },
        { key: 'Ctrl+P / :', desc: 'Палитра команд' },
        { key: 'Tab', desc: 'Смена панели' },
        { key: '?', desc: 'Справка по клавишам' },
      ],
    },
  },
  {
    id: '02-quarantine',
    num: '02',
    en: {
      title: 'Quarantined Actor & Crash Forensics',
      shortTitle: 'Quarantine & Repro',
      family: 'Actors',
      brief:
        'Actor `order-bad` hit its 3-crash `RestartBudget` and entered Quarantine (`RejectReason::RestartLimit`). Filter quarantined keys on `2:Actors`, export a Rust reproducer test from its `FlightRecorder`, and lift quarantine.',
      goals: [
        { id: 'filter_quarantined', label: 'Open `2:Actors` and select `order-bad` (use `f` filter)' },
        { id: 'export_reproducer', label: 'Open Rust Reproducer modal (`x`) for `order-bad`' },
        { id: 'unquarantine_actor', label: 'Unquarantine `order-bad` (`U`) so admissions resume' },
      ],
      hints: [
        'Press `2` for Actors, then press `f` until filter shows `"quarantined"` (or move cursor to `order-bad`).',
        'Press `x` to inspect the generated Rust reproducer test, `Esc` to close, then press `Shift+U` (`U`) to unquarantine.',
      ],
      hotkeys: [
        { key: '2', desc: 'Actors screen' },
        { key: 'f', desc: 'Cycle filter preset' },
        { key: 'x', desc: 'Rust Reproducer modal' },
        { key: 'U', desc: 'Unquarantine actor' },
      ],
      rootCause: {
        prompt: 'Why did `order-bad` stop accepting new messages while sibling orders stayed healthy?',
        options: [
          'The whole Tokio runtime crashed',
          '`order-bad` exhausted its per-key sliding `RestartBudget` after repeated panics and entered Quarantine',
          'Its `idle_timeout` expired',
        ],
        correctIndex: 1,
        explanation:
          'Relega isolates panics per key via `CatchUnwind` + `RestartBudget`. Only the crashing key enters Quarantine (`RejectReason::RestartLimit`).',
      },
    },
    ru: {
      title: 'Карантин актора и экспорт Rust Reproducer',
      shortTitle: 'Карантин актора',
      family: 'Акторы',
      brief:
        'Актор `order-bad` исчерпал лимит `RestartBudget` (3 паники в окне) и попал в карантин (`RejectReason::RestartLimit`). Найдите его на экране `2:Actors`, экспортируйте Rust Reproducer из `FlightRecorder` и выведите ключ из карантина.',
      goals: [
        { id: 'filter_quarantined', label: 'Открыть `2:Actors` и выбрать `order-bad` (фильтр `f`)' },
        { id: 'export_reproducer', label: 'Открыть окно Rust Reproducer (`x`) для `order-bad`' },
        { id: 'unquarantine_actor', label: 'Снять карантин с `order-bad` (клавиша `U`)' },
      ],
      hints: [
        'Нажмите `2` (Actors), затем нажимайте `f` до фильтра `quarantined` (или выберите `order-bad` стрелками).',
        'Нажмите `x` для просмотра Rust Reproducer, закройте по `Esc` и нажмите `Shift+U` (`U`) для снятия карантина.',
      ],
      hotkeys: [
        { key: '2', desc: 'Экран Actors' },
        { key: 'f', desc: 'Переключить фильтр' },
        { key: 'x', desc: 'Rust Reproducer' },
        { key: 'U', desc: 'Снять карантин' },
      ],
      rootCause: {
        prompt: 'Почему `order-bad` перестал принимать события, а соседние заказы продолжили работу?',
        options: [
          'Упал весь рантайм Tokio',
          '`order-bad` исчерпал локальный `RestartBudget` после серии паник и ушёл в Quarantine',
          'Сработал `idle_timeout` пассивации',
        ],
        correctIndex: 1,
        explanation:
          'Relega изолирует паники по ключу через `CatchUnwind` и `RestartBudget`: блокируется только проблемный ключ (`RejectReason::RestartLimit`).',
      },
    },
  },
  {
    id: '03-state-wait-inject',
    num: '03',
    en: {
      title: 'Stuck Wait, Corrupted JSON State & Synthetic Event',
      shortTitle: 'Wait, Patch & Inject',
      family: 'Actors',
      brief:
        'Order `order-stuck` is blocked on an expired 3DS short `WaitSlot` and carries a corrupted JSON field (`"status": "corrupt"`). Cancel its wait, patch its state to `"ready"` via the inline JSON editor (with `expected_revision`), and inject a synthetic event to resume fulfillment.',
      goals: [
        { id: 'cancel_wait', label: 'Cancel the armed short wait on `order-stuck` (`c`)' },
        { id: 'patch_state', label: 'Patch `order-stuck` JSON state via `StateEditor` (`p -> Ctrl+S`)' },
        { id: 'inject_event', label: 'Inject a synthetic JSON event into `order-stuck` (`i -> Enter`)' },
      ],
      hints: [
        'On `2:Actors` select `order-stuck`, press `c` to cancel its active wait.',
        'Press `p` to open `StateEditor`, change `"corrupt"` to `"ready"` (or edit any field cleanly) and press `Ctrl+S`.',
        'Press `i` to open `InjectEvent`, keep valid JSON (e.g. `{"action":"fulfill"}`) and press `Enter`.',
      ],
      hotkeys: [
        { key: 'c', desc: 'Cancel active wait' },
        { key: 'p', desc: 'Inline JSON StateEditor' },
        { key: 'Ctrl+S', desc: 'Save state patch' },
        { key: 'i', desc: 'Inject synthetic event' },
      ],
    },
    ru: {
      title: 'Зависший wait, битый JSON и инъекция события',
      shortTitle: 'Wait, Patch и Inject',
      family: 'Акторы',
      brief:
        'Актор `order-stuck` завис в коротком ожидании 3DS (`WaitSlot`) с битым полем состояния (`"status": "corrupt"`). Отмените wait, исправьте JSON во встроенном редакторе (с проверкой `expected_revision`) и отправьте синтетическое событие для продолжения обработки.',
      goals: [
        { id: 'cancel_wait', label: 'Снять зависший wait на `order-stuck` (клавиша `c`)' },
        { id: 'patch_state', label: 'Сохранить исправленный JSON в `StateEditor` (`p -> Ctrl+S`)' },
        { id: 'inject_event', label: 'Отправить синтетическое событие (`i -> Enter`)' },
      ],
      hints: [
        'На `2:Actors` выберите `order-stuck` и нажмите `c` для отмены активного wait.',
        'Нажмите `p` (`StateEditor`), исправьте `"corrupt"` на `"ready"` и сохраните по `Ctrl+S`.',
        'Нажмите `i` (`InjectEvent`), введите валидный JSON (например, `{"action":"fulfill"}`) и нажмите `Enter`.',
      ],
      hotkeys: [
        { key: 'c', desc: 'Отменить wait' },
        { key: 'p', desc: 'Редактор JSON' },
        { key: 'Ctrl+S', desc: 'Сохранить патч' },
        { key: 'i', desc: 'Инъекция события' },
      ],
    },
  },
  {
    id: '04-unknown-outbox',
    num: '04',
    en: {
      title: '`Unknown` Outbox Effect Reconciliation',
      shortTitle: 'Unknown Outbox',
      family: 'Durable',
      brief:
        'A TCP reset interrupted a non-idempotent payment gateway charge on `order:1042` after `EffectStatus::Claimed` was persisted. `MemoryDurableHost` marked the effect `EffectStatus::Unknown` and blocked dependent effects fail-closed. The payment gateway ledger confirms the charge succeeded: reconcile it on `4:Durable`.',
      goals: [
        { id: 'visit_durable', label: 'Open `4:Durable` and inspect `Unknown` Outbox Effects' },
        { id: 'reconcile_unknown', label: 'Reconcile `order:1042` with `ReconcileAction::ConfirmDelivered` (`r -> Enter`)' },
      ],
      hints: [
        'Press `4` to open `4:Durable`. The Unknown Outbox Effects table is focused by default.',
        'Press `r` to open the Reconcile modal, select `ConfirmDelivered` (first item), and press `Enter`.',
      ],
      hotkeys: [
        { key: '4', desc: 'Durable screen' },
        { key: 'r', desc: 'Open Reconcile modal' },
        { key: 'Enter', desc: 'Apply decision / jump actor' },
      ],
      rootCause: {
        prompt: 'Why did Relega require manual `ConfirmDelivered` instead of automatically retrying the payment charge?',
        options: [
          '`MemoryDurableHost` does not support retries',
          'The effect is non-idempotent and crashed after `Claimed`, so a blind retry risks double-charging the customer',
          'Only SQLite supports automatic outbox delivery',
        ],
        correctIndex: 1,
        explanation:
          'When TCP breaks after a fenced `EffectStatus::Claimed` write on a non-idempotent effect, Relega fails closed to `EffectStatus::Unknown` to prevent double-charging.',
      },
    },
    ru: {
      title: 'Сверка `Unknown` outbox-эффекта (Reconcile)',
      shortTitle: 'Unknown Outbox',
      family: 'Durable',
      brief:
        'Обрыв TCP прервал неидемпотентное списание через платёжный шлюз по заказу `order:1042` уже после записи `EffectStatus::Claimed`. `MemoryDurableHost` перевёл эффект в `EffectStatus::Unknown` и заблокировал очередь fail-closed. По выписке платёжного шлюза платёж прошёл: закройте инцидент на экране `4:Durable`.',
      goals: [
        { id: 'visit_durable', label: 'Открыть `4:Durable` и изучить таблицу `Unknown` Outbox Effects' },
        { id: 'reconcile_unknown', label: 'Выполнить Reconcile -> `ReconcileAction::ConfirmDelivered` (`r -> Enter`)' },
      ],
      hints: [
        'Нажмите `4` (Durable). Фокус сразу стоит на таблице Unknown Outbox Effects.',
        'Нажмите `r` (Reconcile), выберите `ConfirmDelivered` (первый пункт) и нажмите `Enter`.',
      ],
      hotkeys: [
        { key: '4', desc: 'Экран Durable' },
        { key: 'r', desc: 'Открыть Reconcile' },
        { key: 'Enter', desc: 'Применить / перейти к актору' },
      ],
      rootCause: {
        prompt: 'Почему Relega потребовала ручного `ConfirmDelivered` вместо автоматического повтора запроса в платёжный шлюз?',
        options: [
          '`MemoryDurableHost` не умеет повторять эффекты',
          'Эффект неидемпотентен и оборвался после `Claimed`; слепой повтор грозил двойным списанием',
          'Автоматический outbox работает только на SQLite',
        ],
        correctIndex: 1,
        explanation:
          'После записи `EffectStatus::Claimed` результат сетевого вызова неизвестен. Остановка fail-closed в `EffectStatus::Unknown` защищает деньги клиента до ручной сверки.',
      },
    },
  },
  {
    id: '05-exhausted-gap',
    num: '05',
    en: {
      title: 'Exhausted Inbox Head & Stream Subscription `GAP!`',
      shortTitle: 'Exhausted & Stream GAP',
      family: 'Durable',
      brief:
        'Actor `order:2099` exhausted its turn retries due to a transient downstream schema deploy (now fixed), pausing its `durable_inbox` head. Meanwhile `analytics_projection` reports a compacted stream `GAP!` Re-enable the exhausted head and inspect the lagging subscription on `4:Durable`.',
      goals: [
        { id: 'focus_exhausted', label: 'Focus Exhausted Inboxes on `4:Durable` (`Tab`)' },
        { id: 'retry_head', label: 'Re-enable `order:2099` exhausted head (`y`)' },
        { id: 'inspect_subscriptions', label: 'Focus Stream Subscriptions (`Tab`) and inspect `GAP!`' },
      ],
      hints: [
        'Press `4` to open `4:Durable`, then press `Tab` once to move focus to Exhausted Inboxes.',
        'Press `y` to execute Retry Head on `order:2099`, then press `Tab` again to focus Stream Subscriptions.',
      ],
      hotkeys: [
        { key: '4', desc: 'Durable screen' },
        { key: 'Tab', desc: 'Switch Durable panes' },
        { key: 'y', desc: 'Retry exhausted inbox head' },
      ],
    },
    ru: {
      title: 'Исчерпанный Inbox и разрыв стрим-подписки (`GAP!`)',
      shortTitle: 'Exhausted и GAP!',
      family: 'Durable',
      brief:
        'Актор `order:2099` исчерпал попытки выполнения из-за временной ошибки схемы (уже исправлена), и его `durable_inbox` встал на паузу на первом сообщении (head). Параллельно подписка `analytics_projection` показывает `GAP!` после компакции стрима. Возобновите очередь и проверьте подписку на `4:Durable`.',
      goals: [
        { id: 'focus_exhausted', label: 'Перевести фокус на Exhausted Inboxes на `4:Durable` (`Tab`)' },
        { id: 'retry_head', label: 'Возобновить обработку очереди `order:2099` (Retry Head, клавиша `y`)' },
        { id: 'inspect_subscriptions', label: 'Перевести фокус на Stream Subscriptions (`Tab`) и проверить `GAP!`' },
      ],
      hints: [
        'Нажмите `4` (Durable), затем один раз `Tab`, чтобы перейти к Exhausted Inboxes.',
        'Нажмите `y` для Retry Head на `order:2099`, затем ещё раз `Tab` к таблице Stream Subscriptions.',
      ],
      hotkeys: [
        { key: '4', desc: 'Экран Durable' },
        { key: 'Tab', desc: 'Смена панели' },
        { key: 'y', desc: 'Retry exhausted head' },
      ],
    },
  },
  {
    id: '06-routes-tap',
    num: '06',
    en: {
      title: 'Shadowed Route Linter, Heatmap Spike & Live Tap',
      shortTitle: 'Routes & Live Tap',
      family: 'Routes & Tap',
      brief:
        'Operators report errors on `checkout/fail_gateway` and unreachable legacy callbacks. On `3:Routes` inspect the Route Linter shadow warning, sort Live Heatmap by errors (`s`), then open `6:Live Tap` and filter (`/`) for `"fail"` to isolate the failing payload.',
      goals: [
        { id: 'visit_routes', label: 'Inspect Route Linter shadow warning on `3:Routes`' },
        { id: 'sort_heatmap_errors', label: 'Sort Live Route Heatmap by errors (`s`)' },
        { id: 'filter_live_tap', label: 'Open `6:Live Tap` and apply substring filter `/` for `fail`' },
      ],
      hints: [
        'Press `3` for Routes, press `s` once to switch heatmap sort from `hits` to `errors`.',
        'Press `6` for Live Tap, press `/`, type `fail`, and press `Enter`.',
      ],
      hotkeys: [
        { key: '3 / 6', desc: 'Routes / Live Tap' },
        { key: 's', desc: 'Cycle Heatmap sort' },
        { key: '/', desc: 'Filter Live Tap stream' },
        { key: 'Space', desc: 'Pause / resume stream' },
      ],
    },
    ru: {
      title: 'Теневой маршрут, всплеск на Heatmap и Live Tap',
      shortTitle: 'Routes и Live Tap',
      family: 'Маршруты и Tap',
      brief:
        'Операторы сообщают об ошибках в `checkout/fail_gateway` и недостижимом маршруте `legacy`. На `3:Routes` найдите предупреждение Route Linter, отсортируйте Heatmap по ошибкам (`s`), затем на `6:Live Tap` отфильтруйте поток по подстроке `fail` (`/`).',
      goals: [
        { id: 'visit_routes', label: 'Открыть `3:Routes` и проверить предупреждение Route Linter' },
        { id: 'sort_heatmap_errors', label: 'Отсортировать Live Route Heatmap по `errors` (`s`)' },
        { id: 'filter_live_tap', label: 'Открыть `6:Live Tap` и применить фильтр `/` со строкой `fail`' },
      ],
      hints: [
        'Нажмите `3` (Routes), затем нажмите `s`, чтобы переключить сортировку Heatmap на `errors`.',
        'Нажмите `6` (Live Tap), нажмите `/`, введите `fail` и нажмите `Enter`.',
      ],
      hotkeys: [
        { key: '3 / 6', desc: 'Экраны Routes / Live Tap' },
        { key: 's', desc: 'Сортировка Heatmap' },
        { key: '/', desc: 'Фильтр потока' },
        { key: 'Space', desc: 'Пауза / продолжить' },
      ],
    },
  },
  {
    id: '07-partition-quorum',
    num: '07',
    en: {
      title: 'Network Partition, Quorum Lag & Catch-Up Sync',
      shortTitle: 'Partition & Sync',
      family: 'Cluster',
      brief:
        'A network partition isolated `node-3` while nodes `{1, 2}` kept committing slots on shard 0 via majority quorum. Now links have healed, but `node-3` lags behind. Inspect both islands across nodes (`[ / ]`) on `5:Cluster` and trigger catch-up sync (`S`) on `node-3` so logs converge.',
      goals: [
        { id: 'inspect_cluster', label: 'Open `5:Cluster` on `node-1` and inspect shard 0 majority' },
        { id: 'switch_lagging_node', label: 'Switch to lagging `node-3` (`[ / ]`) and compare `last_slot`' },
        { id: 'sync_converged', label: 'Run Trigger Sync (`S`) on `node-3` and converge shard 0 logs' },
      ],
      hints: [
        'Press `5` to view `5:Cluster` on `node-1` (notice `last_slot > node-3`).',
        'Press `]` until active node is `node-3`, check its lower `last_slot`, then press `Shift+S` (`S`) to trigger catch-up sync.',
      ],
      hotkeys: [
        { key: '5', desc: 'Cluster screen' },
        { key: '[ / ]', desc: 'Switch cluster node' },
        { key: 'S', desc: 'Trigger Shard Sync' },
      ],
      rootCause: {
        prompt: 'Why could `{node-1, node-2}` continue committing proposals while isolated `node-3` could not?',
        options: [
          'Because `node-1` has the smallest `node_id`',
          'In a 3-voter Multi-Paxos group, quorum is 2 voters; `{1, 2}` holds majority while isolated `{3}` cannot reach quorum',
          'Because `node-3` is a non-voting worker',
        ],
        correctIndex: 1,
        explanation:
          'Multi-Paxos requires a majority quorum (`floor(N/2) + 1 = 2` of 3). Minority partitions safely stall instead of diverging.',
      },
    },
    ru: {
      title: 'Сетевая партиция, кворум и догон лога (Trigger Sync)',
      shortTitle: 'Партиция и Sync',
      family: 'Кластер',
      brief:
        'Сетевая партиция отрезала `node-3`, пока большинство `{node-1, node-2}` продолжало коммитить слоты шарда 0. Связь восстановилась, но `node-3` отстаёт по `last_slot`. Сравните узлы на `5:Cluster` (`[ / ]`) и запустите Trigger Sync (`S`) на `node-3` для схождения журналов.',
      goals: [
        { id: 'inspect_cluster', label: 'Открыть `5:Cluster` на `node-1` и проверить шард 0' },
        { id: 'switch_lagging_node', label: 'Переключиться на отстающий `node-3` (`[ / ]`)' },
        { id: 'sync_converged', label: 'Запустить Trigger Sync (`S`) на `node-3` до схождения слотов' },
      ],
      hints: [
        'Нажмите `5` (Cluster) и запомните `last_slot` на `node-1`.',
        'Нажимайте `]` до перехода на `node-3`, сравните `last_slot` и нажмите `Shift+S` (`S`) для догона.',
      ],
      hotkeys: [
        { key: '5', desc: 'Экран Cluster' },
        { key: '[ / ]', desc: 'Переключение узла' },
        { key: 'S', desc: 'Trigger Shard Sync' },
      ],
      rootCause: {
        prompt: 'Почему пара `{node-1, node-2}` смогла продолжать коммиты, а изолированный `node-3` остановился?',
        options: [
          'У `node-1` наименьший идентификатор',
          'В группе из 3 voter-ов кворум равен 2: большинство `{1, 2}` собирает кворум, а меньшинство `{3}` не может коммитить',
          'Узел `node-3` не входит в список voter-ов',
        ],
        correctIndex: 1,
        explanation:
          'Multi-Paxos требует строгого большинства (2 из 3). Изолированное меньшинство безопасно ждёт восстановления связи без расхождения истории.',
      },
    },
  },
  {
    id: '08-wal-drain-reconfig',
    num: '08',
    en: {
      title: 'WAL Compaction, Node Drain, Joint Consensus & Reproducer',
      shortTitle: 'WAL, Drain & Reconfig',
      family: 'Cluster',
      brief:
        'Shard 0 accumulated an uncompacted WAL suffix, and `node-3` is scheduled for hardware replacement by joining `node-4`. On `5:Cluster`: compact shard 0 (`C`), drain `node-3` (`D`), reconfigure shard 0 voters to `[1, 2, 4]` via Joint Consensus (`V`), and export a Cluster Reproducer (`x`).',
      goals: [
        { id: 'compact_shard', label: 'Compact shard 0 WAL into snapshot (`C -> y`)' },
        { id: 'drain_node', label: 'Switch to `node-3` and mark it `Draining` (`D -> y`)' },
        { id: 'reconfig_voters', label: 'Reconfigure shard 0 voters to `1, 2, 4` on `node-1` (`V -> Enter -> y`)' },
        { id: 'cluster_repro', label: 'Export deterministic Cluster Reproducer (`x`)' },
      ],
      hints: [
        'On `node-1` (`5:Cluster`) press `Shift+C` (`C`) then `y` to compact shard 0.',
        'Switch to `node-3` with `]` and press `Shift+D` (`D`) then `y` to mark `node-3` `Draining`.',
        'Switch back to `node-1` with `[`, press `Shift+V` (`V`), edit voter list to `"1, 2, 4"`, press `Enter` then `y`.',
        'Press `x` on `5:Cluster` to generate the `relega_cluster::sim::Network` reproducer skeleton.',
      ],
      hotkeys: [
        { key: 'C', desc: 'Compact selected shard' },
        { key: 'D', desc: 'Drain / Undrain active node' },
        { key: 'V', desc: 'Reconfigure Voters (Joint Consensus)' },
        { key: 'x', desc: 'Cluster Reproducer' },
      ],
    },
    ru: {
      title: 'Компакция WAL, Drain узла, Joint Consensus и Reproducer',
      shortTitle: 'WAL, Drain и Reconfig',
      family: 'Кластер',
      brief:
        'У шарда 0 накопился длинный несжатый хвост WAL, а узел `node-3` нужно вывести из кластера и заменить на `node-4`. На `5:Cluster` выполните `CompactShard` (`C`), переведите `node-3` в Drain (`D`), обновите состав voter-ов шарда 0 на `[1, 2, 4]` через Joint Consensus (`V`) и экспортируйте Cluster Reproducer (`x`).',
      goals: [
        { id: 'compact_shard', label: 'Сжать WAL шарда 0 в снимок (`C -> y`)' },
        { id: 'drain_node', label: 'Перейти на `node-3` и перевести его в `Draining` (`D -> y`)' },
        { id: 'reconfig_voters', label: 'Изменить voter-ов шарда 0 на `1, 2, 4` с `node-1` (`V -> Enter -> y`)' },
        { id: 'cluster_repro', label: 'Открыть Cluster Reproducer (`x`)' },
      ],
      hints: [
        'На `node-1` (экран `5:Cluster`) нажмите `Shift+C` (`C`), затем `y` для компакции шарда 0.',
        'Переключитесь на `node-3` (`]`) и нажмите `Shift+D` (`D`), затем `y` для перевода в `Draining`.',
        'Вернитесь на `node-1` (`[`), нажмите `Shift+V` (`V`), введите `"1, 2, 4"`, подтвердите `Enter` и `y`.',
        'Нажмите `x` на `5:Cluster`, чтобы открыть сгенерированный тест `relega_cluster::sim::Network`.',
      ],
      hotkeys: [
        { key: 'C', desc: 'Compact shard WAL' },
        { key: 'D', desc: 'Drain / Undrain узла' },
        { key: 'V', desc: 'Reconfigure Voters' },
        { key: 'x', desc: 'Cluster Reproducer' },
      ],
    },
  },
  {
    id: '09-agents-channels',
    num: '09',
    en: {
      title: 'AI Agent HITL Gate & Omni-Channel 429 Degradation',
      shortTitle: 'Agents HITL & Channels',
      family: 'Agents & Channels',
      brief:
        'Durable agent `run-refund-1042` paused at a fail-closed HITL gate for `billing.refund_payment` ($49.00). Meanwhile Telegram shows 429 rate-limit spikes and coalesced stream lag on `8:Channels`. Review the ReAct trace, settle the HITL gate (`a` or `x`), and inspect channel degradation.',
      goals: [
        { id: 'visit_agents', label: 'Open `7:Agents` and inspect ReAct trace & token budget' },
        { id: 'decide_hitl', label: 'Approve (`a`) or Reject (`x`) pending HITL tool call and confirm' },
        { id: 'visit_channels', label: 'Open `8:Channels` and inspect 429 rate-limit & stream lag' },
      ],
      hints: [
        'Press `7` to open `7:Agents`. Review the HITL PENDING card in the right pane.',
        'Press `a` (approve) or `x` (reject), confirm with `y`, then press `8` to inspect `8:Channels`.',
      ],
      hotkeys: [
        { key: '7 / 8', desc: 'Agents / Channels screens' },
        { key: 'a', desc: 'Approve pending HITL' },
        { key: 'x', desc: 'Reject pending HITL' },
        { key: 'Tab', desc: 'Inspect Trace / MCP / Streams' },
      ],
    },
    ru: {
      title: 'HITL-подтверждение AI-агента и деградация 429 в Omni-каналах',
      shortTitle: 'Агенты HITL и каналы',
      family: 'Агенты и каналы',
      brief:
        'Durable-агент `run-refund-1042` встал на fail-closed HITL-подтверждение вызова `billing.refund_payment` ($49.00). Параллельно канал Telegram на `8:Channels` ловит лимиты 429 и задержку стримов. Изучите трейс ReAct, примите решение по HITL (`a` или `x`) и проверьте канал.',
      goals: [
        { id: 'visit_agents', label: 'Открыть `7:Agents` и проверить ReAct-трейс с бюджетом' },
        { id: 'decide_hitl', label: 'Одобрить (`a`) или отклонить (`x`) ожидающий HITL-запрос и подтвердить' },
        { id: 'visit_channels', label: 'Открыть `8:Channels` и проверить ошибки 429 и лаг стримов' },
      ],
      hints: [
        'Нажмите `7` (Agents) и проверьте карточку HITL PENDING справа.',
        'Нажмите `a` (одобрить) или `x` (отклонить), подтвердите клавишей `y`, затем откройте `8` (Channels).',
      ],
      hotkeys: [
        { key: '7 / 8', desc: 'Экраны Agents / Channels' },
        { key: 'a', desc: 'Одобрить HITL' },
        { key: 'x', desc: 'Отклонить HITL' },
        { key: 'Tab', desc: 'Перейти к Trace / MCP / Streams' },
      ],
    },
  },
  {
    id: '10-prod-cascade',
    num: '10',
    en: {
      title: 'Capstone: Multi-Layer Production Incident',
      shortTitle: 'Prod Incident Capstone',
      family: 'Capstone',
      brief:
        'Paging alert at 03:00! Four layers are degraded simultaneously: (1) `order-vip` is quarantined on `2:Actors`, (2) `order:9001` has an `EffectStatus::Unknown` outbox blocker on `4:Durable`, (3) `node-3` is lagging behind after a brief partition on `5:Cluster`, and (4) `run-escalate-9001` is waiting on HITL approval on `7:Agents`. Stabilize every layer!',
      goals: [
        { id: 'clear_quarantine', label: '`2:Actors`: Unquarantine `order-vip` (`U`)' },
        { id: 'clear_unknown', label: '`4:Durable`: Reconcile `Unknown` effect on `order:9001` (`r`)' },
        { id: 'sync_cluster', label: '`5:Cluster`: Switch to `node-3` and Trigger Sync (`S`)' },
        { id: 'settle_hitl', label: '`7:Agents`: Settle pending HITL gate on `run-escalate-9001` (`a` or `x`)' },
      ],
      hints: [
        'Start on `1:Overview` to see every active alert chip in one strip.',
        '`2:Actors` -> select `order-vip` -> `U`. `4:Durable` -> `r` -> `ConfirmDelivered`.',
        '`5:Cluster` -> switch to `node-3` with `]` -> `S`. `7:Agents` -> switch back to `node-1` -> `a`/`x` -> `y`.',
      ],
      hotkeys: [
        { key: '1', desc: 'Overview alerts strip' },
        { key: '2 -> U', desc: 'Unquarantine actor' },
        { key: '4 -> r', desc: 'Reconcile Unknown outbox' },
        { key: '5 -> S', desc: 'Sync lagging cluster shard' },
        { key: '7 -> a/x', desc: 'Settle HITL gate' },
      ],
      rootCause: {
        prompt: 'What design principle kept this 4-layer failure from causing silent data corruption?',
        options: [
          'Automatic blind retries on every timeout',
          'Fail-closed boundaries: Quarantine stops crash loops, `Unknown` blocks dependent outbox steps, Paxos majority prevents split-brain, and HITL gates destructive tools',
          'Unbounded in-memory queues',
        ],
        correctIndex: 1,
        explanation:
          'Every Relega layer fails closed at its exact safety boundary and surfaces actionable controls directly inside `relega-observer`.',
      },
    },
    ru: {
      title: 'Финальный инцидент: каскадная авария в продакшене',
      shortTitle: 'Финальный инцидент',
      family: 'Финал',
      brief:
        'Алерт в 03:00: сразу четыре слоя в деградации. (1) На `2:Actors` ключ `order-vip` в карантине, (2) на `4:Durable` эффект `order:9001` застрял в `EffectStatus::Unknown`, (3) на `5:Cluster` узел `node-3` отстал после разрыва сети, (4) на `7:Agents` агент `run-escalate-9001` ждёт HITL-решения. Стабилизируйте все слои.',
      goals: [
        { id: 'clear_quarantine', label: '`2:Actors`: снять карантин с `order-vip` (`U`)' },
        { id: 'clear_unknown', label: '`4:Durable`: выполнить Reconcile для `order:9001` (`r`)' },
        { id: 'sync_cluster', label: '`5:Cluster`: переключиться на `node-3` и запустить Sync (`S`)' },
        { id: 'settle_hitl', label: '`7:Agents`: закрыть HITL на `run-escalate-9001` (`a` или `x`)' },
      ],
      hints: [
        'Начните с `1:Overview`: верхняя полоса ALERTS показывает все четыре сбоя сразу.',
        '`2:Actors` -> выберите `order-vip` -> `U`. `4:Durable` -> `r` -> `ConfirmDelivered`.',
        '`5:Cluster` -> переключитесь на `node-3` (`]`) -> `S`. `7:Agents` -> вернитесь на `node-1` -> `a`/`x` -> `y`.',
      ],
      hotkeys: [
        { key: '1', desc: 'Сводка алертов' },
        { key: '2 -> U', desc: 'Снять карантин' },
        { key: '4 -> r', desc: 'Reconcile Unknown' },
        { key: '5 -> S', desc: 'Синхронизация шарда' },
        { key: '7 -> a/x', desc: 'Решение по HITL' },
      ],
      rootCause: {
        prompt: 'Какой принцип удержал каскадный сбой от тихой порчи данных?',
        options: [
          'Бесконечные слепые повторы при каждом таймауте',
          'Границы fail-closed: Quarantine гасит цикл паник, `Unknown` держит outbox, кворум Paxos не допускает split-brain, а HITL блокирует опасные инструменты',
          'Безразмерные очереди в памяти',
        ],
        correctIndex: 1,
        explanation:
          'Каждый слой Relega останавливается на безопасной границе и отдаёт оператору явные рычаги управления через `relega-observer`.',
      },
    },
  },
  {
    id: 'sandbox',
    num: 'LAB',
    isSandbox: true,
    en: {
      title: 'Free Sandbox: Live Chaos Lab',
      shortTitle: 'Chaos Lab',
      family: 'Sandbox',
      brief:
        'Open 3-node Relega cluster running real `relega-cluster::sim::Network` + `MemoryDurableHost` + virtual actors inside WebAssembly. Use the Chaos Controls above the terminal to inject partitions, crash/restart nodes, drop/delay packets, fail disk writes, trigger actor panics, or inject `Unknown` outbox effects — then recover everything through the real TUI.',
      goals: [],
      hints: [
        'Click `"Split {1,2} | {3}"` and watch SWIM peers and shard slots diverge across nodes (`[ / ]`).',
        'Trigger `"Actor Panic Burst"` or `"Inject Unknown Outbox"` and practice resolving them on `2:Actors` and `4:Durable`.',
      ],
      hotkeys: [
        { key: '0..8', desc: 'All 9 observer screens' },
        { key: '[ / ]', desc: 'Switch virtual node' },
        { key: 'Ctrl+P', desc: 'Command Palette' },
        { key: 'C/D/V/S/x', desc: 'Cluster ops on 5:Cluster' },
      ],
    },
    ru: {
      title: 'Свободная песочница: Chaos Lab',
      shortTitle: 'Chaos Lab',
      family: 'Песочница',
      brief:
        'Открытый трёхнодовый кластер на настоящих `relega-cluster::sim::Network`, `MemoryDurableHost` и реестре акторов в WebAssembly. Запускайте сетевые разрывы, падения узлов, задержки и потери пакетов, ошибки диска, паники акторов и `Unknown`-эффекты через панель хаоса, а затем восстанавливайте кластер руками в TUI.',
      goals: [],
      hints: [
        'Нажмите «Разрыв {1,2} | {3}» и сравните SWIM-пиры и слоты на разных узлах (`[ / ]`).',
        'Запустите «Паника актора» или «Unknown Outbox» и отработайте восстановление на экранах `2:Actors` и `4:Durable`.',
      ],
      hotkeys: [
        { key: '0..8', desc: 'Все 9 экранов observer' },
        { key: '[ / ]', desc: 'Смена виртуального узла' },
        { key: 'Ctrl+P', desc: 'Палитра команд' },
        { key: 'C/D/V/S/x', desc: 'Команды на 5:Cluster' },
      ],
    },
  },
];

export function pickCaseCopy(spec: ObserverCaseSpec, locale: Locale): ObserverCaseCopy {
  return locale === 'ru' ? spec.ru : spec.en;
}
