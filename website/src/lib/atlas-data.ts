import type { Locale } from './site';

export interface AtlasLayer {
  id: 'channels' | 'runtime' | 'core' | 'storage' | 'cluster';
  title: string;
  sub: string;
  icon: string;
  summary: string;
  points: Array<[string, string, string]>;
  files: string[];
  flows: string[];
  proof: string;
}

export interface AtlasMode {
  id: string;
  title: string;
  icon: string;
  layers: string[];
  flow: string;
  summary: string;
  notes: Array<[string, string]>;
}

export interface AtlasFlow {
  id: string;
  title: string;
  proof: string;
  steps: Array<[string, string, string, string]>;
}

export interface AtlasCheck {
  id: string;
  title: string;
  detail: string;
  path: string;
  command: string;
  passed: number;
}

export interface AtlasExchange {
  actors: string[];
  arrows: Array<[number, number, string]>;
}

export interface AtlasLocaleBundle {
  metaTitle: string;
  metaDescription: string;
  nav: Array<[string, string, string, string]>;
  ui: {
    homeTitleLine1: string;
    homeTitleLine2: string;
    homeLead: string;
    homeCta: string;
    modesHeading: string;
    backMap: string;
    backFlows: string;
    scenariosHeading: string;
    checkHeading: string;
    filesHeading: string;
    participantsHeading: string;
    flowsTitle: string;
    flowsLead: string;
    stepOf: (step: number, total: number) => string;
    stepCount: (n: number) => string;
    previousStep: string;
    pause: string;
    autoplay: string;
    restart: string;
    next: string;
    howToVerify: string;
    stageAria: string;
    viewStack: string;
    viewLinks: string;
    zoomOut: string;
    zoomIn: string;
    zoomReset: string;
    expand: string;
    collapse: string;
    hintStack: string;
    hintFlow: string;
    hintDevice: string;
    hintRoutes: string;
    checksTitle: string;
    checksLead: string;
    checksNotice: string;
    passedPrefix: string;
    noResult: string;
    copyCommand: string;
    copiedToast: string;
    copyFallbackToast: string;
    otherWaysTitle: string;
    otherWaysBody: string;
    searchPlaceholder: string;
    searchEmpty: string;
    searchTypes: {
      layer: string;
      mode: string;
      flow: string;
      test: string;
    };
    diagram: {
      stackAria: string;
      deviceAria: string;
      routesAria: string;
      sequenceAria: string;
      stepAria: (n: number, label: string) => string;
      deviceNodes: [string, string, string, string, string, string];
      routeNodes: [string, string, string, string, string, string, string, string, string, string];
    };
  };
  layers: AtlasLayer[];
  modes: AtlasMode[];
  flows: AtlasFlow[];
  checks: AtlasCheck[];
  exchanges: Record<string, AtlasExchange>;
}

/**
 * Maps internal docs/*.md references inside Atlas directly to localized Starlight routes.
 */
export const ATLAS_DOC_ROUTES: Record<string, string> = {
  'docs/architecture.md': 'architecture/',
  'docs/messaging.md': 'messaging/',
  'docs/storage.md': 'storage/',
  'docs/cluster.md': 'cluster/',
  'docs/diagrams/README.md': 'diagrams/',
  'docs/dx.md': 'dx/',
  'docs/testing.md': 'testing/',
  'docs/discord-guide.md': 'discord-guide/',
  'docs/omni-channel.md': 'omni-channel/',
};

function makeCheck(
  id: string,
  title: string,
  detail: string,
  path: string,
  args: string,
  passed: number
): AtlasCheck {
  return {
    id,
    title,
    detail,
    path,
    command: `cargo test --locked -p relega${id === 'scene' ? ' ' : '-'}${args}`,
    passed,
  };
}

export const ATLAS_DATA: Record<Locale, AtlasLocaleBundle> = {
  en: {
    metaTitle: 'Architecture Atlas — Relega',
    metaDescription:
      'Interactive engineering blueprint of Relega: 5 architecture layers, step-by-step message flows, crash recovery, and Cargo verification suites.',
    nav: [
      ['map', 'layers', 'System map', 'Map'],
      ['flows', 'route', 'Scenarios', 'Flows'],
      ['checks', 'checks', 'Verification', 'Checks'],
    ],
    ui: {
      homeTitleLine1: 'Relega',
      homeTitleLine2: 'Architecture',
      homeLead:
        'How the Rust framework ingests messages, manages per-key actor state, and recovers cleanly from crashes.',
      homeCta: 'Trace a message',
      modesHeading: 'Execution modes',
      backMap: 'System map',
      backFlows: 'All scenarios',
      scenariosHeading: 'Scenarios',
      checkHeading: 'Verification',
      filesHeading: 'Project files & docs',
      participantsHeading: 'Participating layers',
      flowsTitle: 'Scenarios',
      flowsLead: 'Trace where each decision happens and what survives when a failure hits.',
      stepOf: (s, total) => `Step ${s} of ${total}`,
      stepCount: (n) => `${n} steps`,
      previousStep: 'Previous step',
      pause: 'Pause',
      autoplay: 'Autoplay',
      restart: 'Restart',
      next: 'Next',
      howToVerify: 'How to verify',
      stageAria: 'Interactive architecture diagram',
      viewStack: 'Layers',
      viewLinks: 'Routes',
      zoomOut: 'Zoom out',
      zoomIn: 'Zoom in',
      zoomReset: 'Reset zoom',
      expand: 'Fullscreen',
      collapse: 'Back to notes',
      hintStack: 'Select a layer on the diagram',
      hintFlow: 'Select any step on the diagram',
      hintDevice: 'Direct call on embedded hardware',
      hintRoutes: 'Three hosts executing the same program',
      checksTitle: 'Verification',
      checksLead:
        'Selected local Relega test suites. Expand any row to inspect the source file and copy the exact Cargo command.',
      checksNotice:
        'These suites use local processes and fault models. Live Telegram/Discord APIs and physical ESP32 hardware runs are verified separately.',
      passedPrefix: 'Passed · ',
      noResult: 'Not run',
      copyCommand: 'Copy command',
      copiedToast: 'Command copied',
      copyFallbackToast: 'Command selected — copy from keyboard.',
      otherWaysTitle: 'Other verification layers',
      otherWaysBody:
        'Rust suites verify the implementation, TLA+ models check protocol safety invariants, and D2 diagrams document every control and data path.',
      searchPlaceholder: 'Layer, scenario, crate, or test…',
      searchEmpty: 'Nothing found. Try “queue”, “outbox”, “Paxos”, or “SQLite”.',
      searchTypes: {
        layer: 'Layer',
        mode: 'Mode',
        flow: 'Scenario',
        test: 'Test',
      },
      diagram: {
        stackAria: 'Five architecture layers',
        deviceAria: 'Direct execution without Tokio',
        routesAria: 'Three paths from adapter to program',
        sequenceAria: 'Interaction sequence',
        stepAria: (n, label) => `Step ${n}. ${label}`,
        deviceNodes: [
          'Firmware',
          'Visit command',
          'Entity',
          'State & ID',
          'Aggregate',
          'decide → evolve',
        ],
        routeNodes: [
          'Adapter',
          'Event & key',
          'Registry',
          'FIFO queue',
          'DurableHost',
          'SQLite journal',
          'Cluster',
          'Replica log',
          'Program',
          'Rules & state',
        ],
      },
    },
    layers: [
      {
        id: 'channels',
        title: 'Adapters',
        sub: 'External channels',
        icon: 'send',
        summary:
          'An adapter turns raw platform input into an application event. It chooses the session key and keeps the reply target separate from actor state.',
        points: [
          [
            'Telegram',
            'Extracts chat and sender keys from each Update. Long polling confirms only the contiguous admitted prefix via offset; the Axum webhook in Logged mode returns HTTP 200 strictly after durable write.',
            'crates/tokio/src/webhook.rs',
          ],
          [
            'WebChat & WebRooms',
            'WebChat binds state to a conversation ID while the live socket carries replies. WebRooms enforces membership, separates room and private addresses, and replays missed events from last_cursor.',
            'examples/webrooms/README.md',
          ],
          [
            'Native Discord v10 & Omni',
            'Gateway v10 delivers messages and interactions with guild/channel/user keys and distinct ReplyTarget variants. Omni-Channel links Telegram, Discord, and Web onto one shared actor via /link.',
            'docs/discord-guide.md',
          ],
          [
            'ESP32 Device',
            'Firmware sends commands directly without Telegram types. Over MQTT 5, PUBACK proves broker hop receipt while WireFrame::Ack confirms application commit.',
            'crates/device/src/mqtt5.rs',
          ],
          [
            'Bot API Client & Ecosystem',
            'relega-telegram-types ships generated Bot API 10.5 schemas; relega-telegram-client builds typed requests, streaming drafts, and payments; relega-telegram-http shares policy checks across reqwest and ureq.',
            'crates/telegram-client/README.md',
          ],
        ],
        files: [
          'src/lib.rs',
          'crates/telegram-types/README.md',
          'crates/telegram-http/README.md',
          'crates/telegram-reqwest/README.md',
          'crates/telegram-ureq/README.md',
          'crates/axum/src/lib.rs',
          'crates/telegram-webapp/README.md',
          'crates/device/README.md',
          'docs/omni-channel.md',
        ],
        flows: ['telegram', 'web', 'discord', 'device'],
        proof: 'ingress',
      },
      {
        id: 'runtime',
        title: 'Runtime',
        sub: 'relega-tokio',
        icon: 'runtime',
        summary:
          'The host decides when a turn executes and who owns state. Inside one Registry, events sharing a key run strictly sequentially while sibling keys proceed in parallel.',
        points: [
          [
            'Per-key FIFO queue',
            'Registry::keyed derives a key and enqueues into a bounded FIFO mailbox. One actor runs one turn at a time so double-clicks cannot race and slow chats never stall neighbors.',
            'crates/tokio/src/registry.rs',
          ],
          [
            'Admission & outcome',
            'A local Ticket proves in-memory enqueue; awaiting it yields the turn Outcome. Dropping the ticket leaves admitted work queued, while process crash discards in-memory queues.',
            'crates/tokio/README.md',
          ],
          [
            'Supervision & shutdown',
            'RestartBudget bounds panic restarts and quarantines misbehaving keys without harming siblings. Health probes and graceful drain deadlines separate overload from planned shutdown.',
            'crates/tokio/tests/supervision.rs',
          ],
          [
            'Scheduling',
            'JobRunner and Scheduler feed timed work into handlers. A durable host commits schedule advancement and timer admission inside one atomic transaction.',
            'crates/tokio/src/jobs.rs',
          ],
        ],
        files: [
          'crates/tokio/src/polling.rs',
          'crates/tokio/src/telemetry.rs',
          'crates/testing/tests/rig.rs',
        ],
        flows: ['telegram', 'schedule'],
        proof: 'queues',
      },
      {
        id: 'core',
        title: 'Core',
        sub: 'relega-core',
        icon: 'core',
        summary:
          'Your application defines events, state, and transition rules. One pure program drives thousands of isolated actors across any channel or host.',
        points: [
          [
            'Program & Actor',
            'Actor::receive runs your program on one event: Change::Pass forwards, Handled finishes, Set commits new state. Errors preserve prior state while already-sent side effects remain external.',
            'crates/core/src/bot.rs',
          ],
          [
            'Router, scenes & dialogs',
            'Static plugin chains wire middleware, Grant<T> permissions, and inferred allowed_updates. relega-flow and relega-i18n add persistent flows, @<rev>-fenced live dialogs, 9 widgets, and compile-time i18n.',
            'crates/flow/README.md',
          ],
          [
            'Addressed aggregates',
            'Address pairs a namespace with an entity ID. Pure decide() emits past-tense facts or typed refusals with zero I/O; evolve() applies facts deterministically.',
            'crates/core/src/domain.rs',
          ],
          [
            'Message contracts & retries',
            'Tell requests admission, Ask awaits result, Query reads cleanly, Signal permits drops. Producer-scoped receipts distinguish independent sources and flag conflicting retries.',
            'crates/core/src/messaging.rs',
          ],
          [
            'Channel-neutral #![no_std]',
            'With default features disabled, relega-core compiles under #![no_std] + alloc. Telegram, Discord, regex, and CBOR opt in independently — sensor builds pull zero HTTP or Tokio.',
            'crates/core/README.md',
          ],
        ],
        files: [
          'crates/core/src/scene.rs',
          'crates/core/src/router.rs',
          'crates/flow/README.md',
          'crates/i18n/README.md',
          'crates/macros/README.md',
          'examples/room/src/lib.rs',
          'crates/testing/README.md',
        ],
        flows: ['telegram', 'identity', 'schedule'],
        proof: 'identity',
      },
      {
        id: 'storage',
        title: 'Storage',
        sub: 'relega-storage',
        icon: 'database',
        summary:
          'Durable hosts separate command admission, state commit, and external delivery. Each boundary carries its own explicit receipt.',
        points: [
          [
            'Versioned sessions',
            'Stores persist key, schema version, and state with compare-and-swap versioning and owner-epoch fencing against stale writers.',
            'crates/storage/src/session.rs',
          ],
          [
            'Two transactions',
            'SQLite runs with WAL and synchronous=FULL. Tx1 records intake and receipt; Tx2 commits turn outcome, snapshot, and outbox effects atomically.',
            'crates/sqlite/src/durable.rs',
          ],
          [
            'Outbox & Unknown delivery',
            'Before calling an external endpoint, the dispatcher claims the effect. A lost response on a non-idempotent call records Unknown and blocks dependent effects for that key until reconciled.',
            'crates/storage/src/durable.rs',
          ],
          [
            'Fact streams & replay',
            'Each subscription tracks its own cursor and confirms contiguous prefixes. If history was compacted, Gap demands a compatible snapshot before resuming live replay.',
            'crates/storage/src/event_sourcing.rs',
          ],
          [
            'Workflows & timers',
            'Long-running processes persist named steps and data instead of futures. Waiting frees the actor; a later command or timer resumes from the stored step.',
            'crates/storage/src/workflow.rs',
          ],
          [
            'PostgreSQL & Redis/Valkey',
            'PostgreSQL implements KeyValueStore and transactional DurableHost (with OS crash tests), while Redis/Valkey provides atomic Lua CAS and native TTL.',
            'crates/postgres/src/lib.rs',
          ],
        ],
        files: [
          'crates/redis/src/lib.rs',
          'crates/storage/src/schedule.rs',
          'crates/storage/src/dedup.rs',
          'docs/messaging.md',
          'docs/storage.md',
        ],
        flows: ['durable', 'unknown', 'web', 'schedule'],
        proof: 'commit',
      },
      {
        id: 'cluster',
        title: 'Cluster',
        sub: 'relega-cluster',
        icon: 'network',
        summary:
          'A replicated consensus log orders commands and assigns key ownership. In a three-voter cluster, any two voters form a quorum.',
        points: [
          [
            'Sans-I/O protocol & driver',
            'Replica::step consumes events synchronously and returns actions. Simulation executes them deterministically in memory; cluster-net drives real TCP, mTLS, disk, and timers.',
            'crates/cluster/src/replica.rs',
          ],
          [
            'Paxos & disk fsync',
            'Rounds collect quorum Promise then Accepted votes. Voters persist state with fsync before answering dependent RPCs; without a majority, no new slot can decide.',
            'crates/cluster-net/src/disk.rs',
          ],
          [
            'Ownership claims',
            'SWIM detects peers and HRW ranks candidates, but only a committed Claim grants execution rights. The owner reads snapshot + input, computes off-protocol, and proposes Finish.',
            'crates/cluster-net/src/placement.rs',
          ],
          [
            'Live handoff & fencing',
            'Drain stops new turns on the old owner and Activate hands over with a higher epoch. On failure, Recover fences stale tickets so late Finish proposals are rejected.',
            'crates/cluster/src/chat.rs',
          ],
          [
            'External delivery claims',
            'DiskClaimLog records each attempt before calling external APIs using DeliveryId(key, seq, idx). Non-idempotent receivers require explicit reconciliation on lost responses.',
            'crates/cluster-net/src/delivery.rs',
          ],
        ],
        files: [
          'crates/cluster/tests/reconfig_and_compaction.rs',
          'crates/cluster-net/src/node.rs',
          'crates/cluster-telegram/src/lib.rs',
          'crates/cluster/src/sim.rs',
          'specs/tla/README.md',
          'docs/cluster.md',
        ],
        flows: ['quorum', 'handoff', 'unknown'],
        proof: 'votes',
      },
    ],
    modes: [
      {
        id: 'local',
        title: 'Local actor',
        icon: 'laptop',
        layers: ['channels', 'runtime', 'core'],
        flow: 'telegram',
        summary:
          'Best when in-process memory is enough. One Registry owns a dedicated FIFO queue and state for every active key.',
        notes: [
          [
            'Who decides',
            'Actor::receive can run directly or inside Tokio Registry, where same-key turns execute serially while different keys run concurrently.',
          ],
          [
            'What survives a crash',
            'State survives socket reconnects while the process stays up. Process restart clears in-memory queues and state; external API calls already sent may have succeeded.',
          ],
        ],
      },
      {
        id: 'durable',
        title: 'SQLite durable host',
        icon: 'database',
        layers: ['channels', 'core', 'storage'],
        flow: 'durable',
        summary:
          'For a single node that must resume cleanly after crashes. Durable admission and result commit execute in two explicit transactions.',
        notes: [
          [
            'Who decides',
            'Your program computes transitions from the stored input and snapshot. SqliteDurableHost commits outcome, snapshot, and outbox effects before dispatching externally.',
          ],
          [
            'What survives a crash',
            'Inputs, receipts, state versions, and pending outbox effects survive restarts. Ambiguous external calls are isolated as Unknown until reconciled.',
          ],
        ],
      },
      {
        id: 'replicated',
        title: 'Replicated cluster',
        icon: 'network',
        layers: ['channels', 'core', 'cluster'],
        flow: 'handoff',
        summary:
          'For multiple nodes sharing a replicated consensus log. A quorum orders per-key commands while an epoch-fenced owner runs the handler.',
        notes: [
          [
            'Who decides',
            'The log grants ownership for a specific epoch. The active owner runs application logic and commits Finish back into the quorum log.',
          ],
          [
            'What survives a crash',
            'Snapshots, queues, and pending effects move cleanly to the next owner. Losing quorum halts new writes safely instead of splitting state.',
          ],
        ],
      },
      {
        id: 'device',
        title: 'ESP32 device',
        icon: 'chip',
        layers: ['channels', 'core'],
        flow: 'device',
        summary:
          'For embedded hardware running local #![no_std] decisions without Tokio. The board owns sensor readings while a server owns desired configuration.',
        notes: [
          [
            'Who decides',
            'Local Entity applies commands serially and tracks one pending unacknowledged fact; new commands wait until that fact is confirmed.',
          ],
          [
            'What survives a crash',
            'FlashStore alternates two CRC32-verified slots across writes. Power-cut recovery is verified on host flash models; physical board tests run separately.',
          ],
        ],
      },
    ],
    flows: [
      {
        id: 'telegram',
        title: 'Telegram message',
        proof: 'scene',
        steps: [
          [
            'channels',
            'Command /name arrives',
            'In a private chat, a user starts registration. The client fetches an Update via getUpdates, reads the text, and determines where to reply.',
            'getUpdates → Update',
          ],
          [
            'runtime',
            'Per-key queue selected',
            'By default the key combines chat and sender IDs. Registry places the event into that key’s bounded FIFO mailbox and returns an admission Ticket.',
            '(chat, sender) → Registry',
          ],
          [
            'core',
            'Actor executes turn',
            'Actor invokes the shared program. The plugin feeds the text to Profile::step; Idle + /name transitions to Name with a prompt.',
            'Idle + /name → Name',
          ],
          [
            'channels',
            'Plugin sends prompt',
            'The Telegram plugin executes SendMessage("What is your name?"). In direct local mode the HTTP call happens during the turn.',
            'SendMessage → Bot API',
          ],
          [
            'core',
            'State commits',
            'Change::Set replaces session state with Profile::Name so the next message lands on the name-entry step. On error, prior state remains intact.',
            'Change::Set(Profile::Name)',
          ],
          [
            'runtime',
            'Queue advances',
            'The mailbox moves to the next queued event. Long polling advances offset across the admitted prefix without claiming the user read the message.',
            'Ticket → Outcome',
          ],
        ],
      },
      {
        id: 'durable',
        title: 'Webhook + SQLite commit',
        proof: 'webhook',
        steps: [
          [
            'channels',
            'Axum receives webhook',
            'In Logged mode the adapter checks the secret header, size limit, and payload format before touching the host.',
            'POST → Update',
          ],
          [
            'storage',
            'Intake persisted (Tx1)',
            'The first transaction stores the input and dedup receipt. Retrying the same ID returns the stored receipt; crashing afterwards keeps the command queued.',
            'Tx1 · admit',
          ],
          [
            'channels',
            'Telegram gets HTTP 200',
            'HTTP 200 is sent only after durable commit. Inline Bot API webhook replies are disabled in Logged mode because the turn may still be pending.',
            'HTTP 200 · admitted',
          ],
          [
            'core',
            'Program computes turn',
            'The worker loads the head input and current snapshot, then computes the next state and outgoing effects.',
            'input + snapshot → decision',
          ],
          [
            'storage',
            'Outcome committed (Tx2)',
            'The second transaction writes result, new snapshot, and outbox effects together. Duplicate deliveries inside the dedup window never rerun the turn.',
            'Tx2 · complete_turn',
          ],
          [
            'channels',
            'Outbox dispatches reply',
            'A dispatcher claims the outbox effect and sends it externally, marking Delivered once confirmed.',
            'outbox → Delivered',
          ],
        ],
      },
      {
        id: 'unknown',
        title: 'Lost external response',
        proof: 'commit',
        steps: [
          [
            'storage',
            'Turn already committed',
            'The state change is durable and outbox[0] is queued for delivery. Command receipt and effect delivery status are tracked separately.',
            'Committed · outbox[0]',
          ],
          [
            'storage',
            'Attempt claimed on disk',
            'The host claims the effect before dialing the remote service, leaving an auditable trail even if the process crashes mid-flight.',
            'claim_next_effect',
          ],
          [
            'channels',
            'Connection drops',
            'The receiver may have executed the action, but the response was lost. Blindly retrying a non-idempotent call could create a duplicate order.',
            'send → timeout',
          ],
          [
            'storage',
            'Key pauses for reconciliation',
            'The ambiguous non-idempotent effect becomes Unknown and blocks dependent effects on this key while unrelated keys keep flowing.',
            'Unknown → BlockedByUnknown',
          ],
          [
            'storage',
            'Authorized reconciliation',
            'Once an authorized check confirms the receiver executed the call, reconcile_unknown marks it Delivered and unblocks the queue.',
            'reconcile_unknown → Delivered',
          ],
        ],
      },
      {
        id: 'web',
        title: 'WebRooms reconnect',
        proof: 'rooms',
        steps: [
          [
            'channels',
            'Browser reconnects',
            'The server checks session auth, Origin, and room membership. The client sends its last confirmed position using WebSocket protocol v2.',
            'v = 2 · last_cursor',
          ],
          [
            'core',
            'Address resolved',
            'Shared room state and private member dialogs have separate addresses. Reconnecting swaps the socket while preserving identity.',
            'room ≠ (room, user)',
          ],
          [
            'storage',
            'Missed facts queried',
            'The host reads published facts after last_cursor. Refusals advance the input queue without inventing fake stream facts.',
            'poll_subscription',
          ],
          [
            'channels',
            'Replay before live',
            'Missed history streams before live broadcasts switch in. Acknowledgments advance strictly across contiguous prefixes.',
            'replay → live',
          ],
          [
            'storage',
            'Compacted gap handling',
            'If last_cursor predates compaction, the server emits Gap so the client resyncs from a compatible snapshot and cursor.',
            'Gap → resync_required',
          ],
        ],
      },
      {
        id: 'identity',
        title: 'Two producers, same ID',
        proof: 'identity',
        steps: [
          [
            'channels',
            'Two sensors send Visit',
            'Sensors A and B independently number their first command as 1, both targeting the same room address.',
            'A / 1 · B / 1',
          ],
          [
            'core',
            'Source-scoped receipt',
            'Receipt keys include producer identity, so both commands are distinct and the room aggregate applies two Visited events.',
            '0 → 1 → 2',
          ],
          [
            'core',
            'Sensor A retries',
            'Retrying A / 1 with identical payload matches the existing receipt. Changing immutable payload fields raises a Conflict.',
            'A / 1 → duplicate',
          ],
          [
            'core',
            'Exact count preserved',
            'After three transmissions the room records exactly two visits. Caller timeout ends waiting without rolling back an admitted write.',
            'Query → 2',
          ],
        ],
      },
      {
        id: 'quorum',
        title: 'Quorum consensus round',
        proof: 'votes',
        steps: [
          [
            'cluster',
            'Ballot opens',
            'The proposer picks a ballot number for a log slot and broadcasts Prepare. The Sans-I/O protocol emits actions for the network driver.',
            'Prepare → 3 voters',
          ],
          [
            'cluster',
            'Promises fsynced',
            'Each voter writes its promise to disk via fsync before returning Promise along with any previously accepted value.',
            'fsync → Promise',
          ],
          [
            'cluster',
            'Value selected',
            'With a majority of promises, the proposer respects the highest-ballot accepted value if present, then sends Accept.',
            '2 of 3 → Accept',
          ],
          [
            'cluster',
            'Quorum decides slot',
            'Voters persist votes before returning Accepted. Once a majority agrees, the slot is Decided and the contiguous prefix applies.',
            'Accepted × 2 → Decided',
          ],
          [
            'cluster',
            'Minority partition safety',
            'A lone voter cannot decide new slots. When connectivity returns, lagging replicas catch up from the quorum log or snapshot.',
            '1 of 3 · no quorum',
          ],
        ],
      },
      {
        id: 'handoff',
        title: 'Owner handoff & fencing',
        proof: 'handoff',
        steps: [
          [
            'cluster',
            'Node A owns the key',
            'A committed Claim lets node A start a turn in epoch 1. Ownership comes from the log, never mere liveness guesses.',
            'Claim → Begin · epoch 1',
          ],
          [
            'cluster',
            'Handoff starts',
            'Drain stops node A from starting new turns while new inputs keep queueing. In planned transfer, Activate follows cleanly.',
            'Drain(A → B)',
          ],
          [
            'cluster',
            'Node A crashes mid-turn',
            'Here A stalls before Finish. The quorum commits Recover with epoch 2 for node B; any late Finish(1) from A is fenced as Stale.',
            'Finish(1) → Stale',
          ],
          [
            'core',
            'Node B resumes from log',
            'Node B reads the last committed snapshot and pending input, recomputing the transition without migrating tasks or sockets.',
            'Begin(2) → decision',
          ],
          [
            'cluster',
            'Single commit in epoch 2',
            'Finish(2) commits the new snapshot and outbox effects atomically. External delivery tracks its own claims separately.',
            'Finish(2) → snapshot + effects',
          ],
        ],
      },
      {
        id: 'schedule',
        title: 'Timer vs cancel race',
        proof: 'schedule',
        steps: [
          [
            'runtime',
            'Deadline arrives',
            'The scheduler sees a due timer at the exact moment a user tries to cancel the job.',
            'due ↔ cancel',
          ],
          [
            'storage',
            'One atomic winner',
            'In a durable host, timer command admission and schedule advancement share one transaction. If cancel committed first, no timer fires.',
            'admit + advance',
          ],
          [
            'core',
            'Workflow resumes step',
            'The program loads step name and payload without persisting async futures; retries map to the same firing.',
            'WorkflowMachine → step',
          ],
          [
            'storage',
            'Crash recovery',
            'After restart, the new process finds the admitted timer input or its committed outcome cleanly.',
            'restart → resume',
          ],
        ],
      },
      {
        id: 'device',
        title: 'ESP32 & MQTT 5',
        proof: 'mqtt',
        steps: [
          [
            'core',
            'Local reading recorded',
            'The on-device aggregate applies Visit and produces one pending Visited fact until acknowledged.',
            'Visit → Visited',
          ],
          [
            'channels',
            'Packet staged to flash',
            'The engine checks CBOR and MQTT bounds; FlashStore writes the inactive slot with CRC32 verification.',
            'CBOR → FlashStore',
          ],
          [
            'channels',
            'Broker hop confirmed',
            'QoS 1 PUBLISH receives PUBACK, proving the broker accepted the packet — not yet application commit.',
            'PUBLISH → PUBACK',
          ],
          [
            'channels',
            'Application acknowledges',
            'WireFrame::Ack completes the command end-to-end. Re-sending with the original ID stays idempotent after reconnect.',
            'WireFrame::Ack',
          ],
        ],
      },
      {
        id: 'discord',
        title: 'Discord interaction',
        proof: 'discord',
        steps: [
          [
            'channels',
            'Gateway delivers event',
            'The adapter parses MESSAGE_CREATE or INTERACTION_CREATE and separates channel replies from interaction updates.',
            'Gateway → DiscordEvent',
          ],
          [
            'channels',
            'Key & target derived',
            'Guild member keys combine guild, channel, and user; shared rooms can explicitly scope to (guild, channel).',
            'GuildMember · ReplyTarget',
          ],
          [
            'core',
            'Shared scene runs',
            'The exact same Profile scene used in Telegram handles confirmation and transitions Confirm + yes → Saved.',
            'Confirm + yes → Saved',
          ],
          [
            'storage',
            'Durable outbox commit',
            'With durable persistence enabled, state and outgoing HTTP reply commit atomically into SQLite.',
            'SqliteDurableHost → outbox',
          ],
          [
            'channels',
            'HTTP response dispatched',
            'ReplyTarget selects the exact Discord REST call; lost responses stay Unknown rather than blindly double-posting.',
            'ReplyTarget → HTTP',
          ],
        ],
      },
    ],
    checks: [
      makeCheck('scene', 'Telegram registration scene', 'Shared scene across independent actors, API errors, and cancel-in-flight without live tokens.', 'tests/scenes.rs', '--test scenes', 8),
      makeCheck('ingress', 'Axum webhook intake', 'Secret validation, body size caps, HTTP status mapping, and AckBoundary modes.', 'crates/axum/tests/webhook.rs', 'axum --test webhook', 5),
      makeCheck('poll', 'Long polling loop', 'Local HTTP server verifies offset prefix confirmation and update dispatch.', 'crates/tokio/tests/poll_http.rs', 'tokio --test poll_http', 4),
      makeCheck('client', 'Client middleware & retry', 'Transformer ordering, retry policies, and redacted transport error handling.', 'crates/telegram-client/tests/middleware_retry.rs', 'telegram-client --test middleware_retry', 8),
      makeCheck('queues', 'Per-key FIFO mailboxes', 'Ordering guarantees, backpressure rejection, and independent sibling progress.', 'crates/tokio/tests/events.rs', 'tokio --test events', 2),
      makeCheck('supervision', 'Restart budgets & quarantine', 'Panic isolation, restart quotas, sibling availability, and host health.', 'crates/tokio/tests/supervision.rs', 'tokio --test supervision', 8),
      makeCheck('identity', 'Command identity & dedup', 'Producer-scoped receipts, idempotent retries, payload conflicts, and operation kinds.', 'crates/core/tests/messaging.rs', 'core --test messaging', 5),
      makeCheck('store', 'Versioned SQLite sessions', 'Conditional CAS writes, recovery, stale-epoch fencing, and failure logs.', 'crates/sqlite/tests/sqlite_kv.rs', 'sqlite --test sqlite_kv', 3),
      makeCheck('webhook', 'Durable webhook recovery', 'Write stalls, process stop, and outbox resume after restart.', 'crates/sqlite/tests/webhook_durable.rs', 'sqlite --test webhook_durable', 1),
      makeCheck('commit', 'Turns, outbox & streams', 'Crash injection across Tx1/Tx2, Unknown gating, cursors, and Gap recovery.', 'crates/sqlite/tests/durable_turns.rs', 'sqlite --test durable_turns', 8),
      makeCheck('schedule', 'Timer vs cancel races', 'Virtual clocks, injected faults, and atomic timer admission.', 'crates/sqlite/tests/schedules.rs', 'sqlite --test schedules', 4),
      makeCheck('replay', 'Event-sourced compaction', 'Full replay, snapshot + tail, version conflicts, and interrupted compaction recovery.', 'crates/sqlite/tests/event_sourcing.rs', 'sqlite --test event_sourcing', 3),
      makeCheck('mqtt', 'MQTT 5 & FlashStore', 'Host MQTT 5 exchange, QoS 1 acks, and CBOR codec checks (physical ESP32 board separate).', 'crates/device/tests/mqtt5_and_cross_version.rs', 'device --test mqtt5_and_cross_version', 5),
      makeCheck('discord', 'Discord adapter & durable outbox', 'Recorded Discord events, ReplyTarget routing, reconnects, and SQLite outbox.', 'examples/discord/src/tests.rs', 'discord --features durable --bin relega-discord', 4),
      makeCheck('webchat', 'WebChat socket swaps', 'Reconnects, concurrent tabs, frame filtering, and conversation isolation.', 'examples/webchat/src/tests.rs', 'webchat --bin relega-webchat', 4),
      makeCheck('wire', 'Live replica reconfiguration', 'Growing 3→5 voters on disk, chunked InstallSnapshot, and crash during compaction.', 'crates/cluster-net/tests/reconfig_and_compaction.rs', 'cluster-net --test reconfig_and_compaction', 6),
      makeCheck('joint', 'Simulated Joint Consensus', 'Two-commit Joint Consensus and snapshot recovery in the deterministic simulator.', 'crates/cluster/tests/reconfig_and_compaction.rs', 'cluster --test reconfig_and_compaction', 3),
      makeCheck('rooms', 'WebRooms history & revocation', 'Replay after restart, access revocation, cursor gaps, and gateway transfer.', 'examples/webrooms/src/tests.rs', 'webrooms --features durable --tests', 10),
      makeCheck('votes', 'Quorum & disk fsync', 'Three local voters, minority halt, restarts, and lag catch-up without duplicate slots.', 'crates/cluster-net/tests/disk_and_quorum.rs', 'cluster-net --test disk_and_quorum', 6),
      makeCheck('handoff', 'Cluster key handoff', 'Planned transfer, return to prior owner, and Finish vs Recover fencing races.', 'crates/cluster-net/tests/network_and_handoff.rs', 'cluster-net --test network_and_handoff', 5),
      makeCheck('external', 'Cluster external delivery', 'Post-handoff delivery, deduplication, dual gateways, and manual reconciliation.', 'crates/cluster-net/tests/external_delivery.rs', 'cluster-net --test external_delivery', 3),
      makeCheck('distributed', 'Faults & TLA+ trace check', 'Partitions, linearizable history validation, and trace comparison against TLA+.', 'crates/cluster-net/tests/distributed_verification.rs', 'cluster-net --test distributed_verification', 5),
      makeCheck('process', 'Clustered workflows', 'Multi-step booking, duplicate confirmation, and compensation across handoffs.', 'crates/cluster-net/tests/workflows_and_handoff.rs', 'cluster-net --test workflows_and_handoff', 3),
    ],
    exchanges: {
      telegram: {
        actors: ['Telegram', 'Adapter', 'Registry', 'Program'],
        arrows: [
          [0, 1, 'Update /name'],
          [1, 2, 'dispatch'],
          [2, 3, 'Actor::receive'],
          [3, 0, 'SendMessage'],
          [3, 2, 'Change::Set'],
          [2, 1, 'Outcome'],
        ],
      },
      durable: {
        actors: ['Telegram', 'Axum', 'Host', 'Program'],
        arrows: [
          [0, 1, 'POST'],
          [1, 2, 'admit'],
          [1, 0, 'HTTP 200'],
          [2, 3, 'Input & snapshot'],
          [3, 2, 'complete_turn'],
          [2, 0, 'Outbox send'],
        ],
      },
      unknown: {
        actors: ['Program', 'Host', 'Dispatcher', 'Receiver'],
        arrows: [
          [0, 1, 'Outcome'],
          [2, 1, 'Claim'],
          [2, 3, 'No reply'],
          [2, 1, 'Unknown'],
          [2, 1, 'Reconcile'],
        ],
      },
      web: {
        actors: ['Browser', 'Gateway', 'Host'],
        arrows: [
          [0, 1, 'last_cursor'],
          [1, 2, 'Address & auth'],
          [2, 1, 'Facts after cursor'],
          [1, 0, 'replay → live'],
          [2, 1, 'Compacted · Gap'],
        ],
      },
      identity: {
        actors: ['Sensor A', 'Sensor B', 'Host', 'Room'],
        arrows: [
          [0, 2, 'Visit · A / 1'],
          [1, 2, 'Visit · B / 1'],
          [0, 2, 'Retry A / 1'],
          [3, 2, 'Count = 2'],
        ],
      },
      quorum: {
        actors: ['Proposer', 'Voters', 'Disks'],
        arrows: [
          [0, 1, 'Prepare'],
          [1, 2, 'fsync promise'],
          [0, 1, 'Accept'],
          [1, 0, 'Accepted × 2'],
          [1, 0, 'Partition · 1 vote'],
        ],
      },
      handoff: {
        actors: ['Node A', 'Log', 'Node B', 'Program'],
        arrows: [
          [0, 1, 'Begin · 1'],
          [0, 1, 'Drain'],
          [2, 1, 'Recover'],
          [2, 3, 'New turn'],
          [2, 1, 'Finish · 2'],
        ],
      },
      schedule: {
        actors: ['Scheduler', 'Host', 'Program'],
        arrows: [
          [0, 1, 'Deadline due'],
          [1, 0, 'Admit committed'],
          [1, 2, 'Timer command'],
          [1, 2, 'After restart'],
        ],
      },
      device: {
        actors: ['Sensor', 'Device', 'Broker', 'App'],
        arrows: [
          [0, 1, 'Visit'],
          [1, 2, 'PUBLISH'],
          [2, 1, 'PUBACK'],
          [3, 1, 'WireFrame::Ack'],
        ],
      },
      discord: {
        actors: ['Discord', 'Adapter', 'Program', 'SQLite'],
        arrows: [
          [0, 1, 'Gateway'],
          [1, 2, 'Key & event'],
          [2, 1, 'Transition'],
          [1, 3, 'Commit'],
          [1, 0, 'HTTP reply'],
        ],
      },
    },
  },
  ru: {
    metaTitle: 'Атлас архитектуры — Relega',
    metaDescription:
      'Интерактивный инженерный атлас Relega: 5 слоёв архитектуры, маршруты сообщений, восстановление после сбоев и команды запуска тестов Cargo.',
    nav: [
      ['map', 'layers', 'Карта системы', 'Карта'],
      ['flows', 'route', 'Сценарии', 'Сценарии'],
      ['checks', 'checks', 'Проверки', 'Проверки'],
    ],
    ui: {
      homeTitleLine1: 'Архитектура',
      homeTitleLine2: 'Relega',
      homeLead:
        'Как Rust-фреймворк принимает сообщения, управляет состоянием акторов и восстанавливается после сбоев.',
      homeCta: 'Путь сообщения',
      modesHeading: 'Режимы работы',
      backMap: 'Карта системы',
      backFlows: 'Все сценарии',
      scenariosHeading: 'Сценарии',
      checkHeading: 'Проверка',
      filesHeading: 'Файлы проекта и главы',
      participantsHeading: 'Участники',
      flowsTitle: 'Сценарии',
      flowsLead: 'Проследите, где принимается решение и что произойдёт при сбое.',
      stepOf: (s, total) => `Шаг ${s} из ${total}`,
      stepCount: (n) => `${n} шаг${n < 5 ? 'а' : 'ов'}`,
      previousStep: 'Предыдущий шаг',
      pause: 'Пауза',
      autoplay: 'Автовоспроизведение',
      restart: 'Сначала',
      next: 'Дальше',
      howToVerify: 'Как это проверить',
      stageAria: 'Интерактивная схема',
      viewStack: 'Слои',
      viewLinks: 'Связи',
      zoomOut: 'Уменьшить',
      zoomIn: 'Увеличить',
      zoomReset: 'Сбросить масштаб',
      expand: 'На весь экран',
      collapse: 'Вернуться к описанию',
      hintStack: 'Выберите слой на схеме',
      hintFlow: 'Выберите шаг на схеме',
      hintDevice: 'Прямой вызов на устройстве',
      hintRoutes: 'Три способа выполнить одну программу',
      checksTitle: 'Проверки',
      checksLead:
        'Выборка локальных тестов Relega. Раскройте строку, чтобы увидеть исходник и команду для запуска из корня проекта.',
      checksNotice:
        'Проверки используют локальные процессы и модели отказов. Внешние API Telegram и Discord, а также физическая плата ESP32 в этот прогон не входят.',
      passedPrefix: 'Пройдено · ',
      noResult: 'Нет результата',
      copyCommand: 'Скопировать команду',
      copiedToast: 'Команда скопирована',
      copyFallbackToast: 'Команда выделена. Скопируйте её с клавиатуры.',
      otherWaysTitle: 'Другие способы проверки',
      otherWaysBody:
        'Тесты на Rust проверяют реализацию. Модели TLA+ описывают протокол и его инварианты. Диаграммы D2 показывают последовательности вызовов.',
      searchPlaceholder: 'Слой, сценарий, модуль или проверка…',
      searchEmpty: 'Ничего не найдено. Попробуйте «очередь», outbox, Paxos или SQLite.',
      searchTypes: {
        layer: 'Слой',
        mode: 'Режим',
        flow: 'Сценарий',
        test: 'Тест',
      },
      diagram: {
        stackAria: 'Пять слоёв архитектуры',
        deviceAria: 'Вызов без Tokio',
        routesAria: 'Три пути от адаптера к программе',
        sequenceAria: 'Последовательность взаимодействий',
        stepAria: (n, label) => `Шаг ${n}. ${label}`,
        deviceNodes: [
          'Прошивка',
          'Команда Visit',
          'Entity',
          'Состояние и ID',
          'Агрегат',
          'decide → evolve',
        ],
        routeNodes: [
          'Адаптер',
          'Событие и ключ',
          'Registry',
          'Очередь FIFO',
          'DurableHost',
          'Журнал SQLite',
          'Кластер',
          'Журнал реплик',
          'Программа',
          'Правила и состояние',
        ],
      },
    },
    layers: [
      {
        id: 'channels',
        title: 'Адаптеры',
        sub: 'Внешние каналы',
        icon: 'send',
        summary:
          'Адаптер превращает входящие данные в событие приложения. Он выбирает ключ сессии и отдельно определяет, куда отправить ответ.',
        points: [
          [
            'Telegram',
            'Из Update получаем ключ чата и отправителя. При polling следующий getUpdates с повышенным offset подтверждает принятый префикс. Вебхук Axum в режиме Logged отвечает 200 только после устойчивой записи.',
            'crates/tokio/src/webhook.rs',
          ],
          [
            'WebChat и WebRooms',
            'В WebChat состояние привязано к диалогу, а соединение служит для ответа. WebRooms проверяет доступ и разделяет общий адрес комнаты и личный адрес участника. После разрыва клиент передаёт last_cursor.',
            'examples/webrooms/README.md',
          ],
          [
            'Discord v10 и Omni',
            'Gateway v10 передаёт сообщения и взаимодействия с ключами сервера, канала и участника. Омниканальный слой связывает Telegram, Discord и Web в одну сессию через /link.',
            'docs/discord-guide.md',
          ],
          [
            'Устройство ESP32',
            'Прошивка передаёт текст или команду без объекта Telegram. В режиме MQTT подтверждение PUBACK доказывает приём брокером. Окончательный результат даёт отдельный ответ приложения.',
            'crates/device/src/mqtt5.rs',
          ],
          [
            'Клиент Bot API и экосистема',
            'relega-telegram-types содержит сгенерированные типы Bot API 10.5. relega-telegram-client собирает все 194 типизированных запроса, стриминг и платежи. relega-telegram-http делит общие правила между reqwest и ureq.',
            'crates/telegram-client/README.md',
          ],
        ],
        files: [
          'src/lib.rs',
          'crates/telegram-types/README.md',
          'crates/telegram-http/README.md',
          'crates/telegram-reqwest/README.md',
          'crates/telegram-ureq/README.md',
          'crates/axum/src/lib.rs',
          'crates/telegram-webapp/README.md',
          'crates/device/README.md',
          'docs/omni-channel.md',
        ],
        flows: ['telegram', 'web', 'discord', 'device'],
        proof: 'ingress',
      },
      {
        id: 'runtime',
        title: 'Рантайм',
        sub: 'relega-tokio',
        icon: 'runtime',
        summary:
          'Хост решает, когда выполнить ход и кто владеет состоянием. Внутри одного Registry события с одинаковым ключом обрабатываются по очереди.',
        points: [
          [
            'Очередь на ключ',
            'Registry::keyed вычисляет ключ и передаёт событие в ограниченную очередь FIFO. Один актор выполняет один ход за раз. Другие ключи продолжают работу независимо.',
            'crates/tokio/src/registry.rs',
          ],
          [
            'Приём и результат',
            'Локальный Ticket выдаётся после помещения в память. Ожидание показывает результат хода. Если вызывающий перестал ждать, уже принятое событие остаётся в очереди. При перезапуске процесса эта очередь теряется.',
            'crates/tokio/README.md',
          ],
          [
            'Сбои и остановка',
            'Политика повторного запуска ограничивает число перезапусков проблемного актора. Когда лимит исчерпан, ключ попадает в карантин. Метрики и health помогают отличить перегрузку от штатной остановки.',
            'crates/tokio/tests/supervision.rs',
          ],
          [
            'Расписание',
            'JobRunner и Scheduler передают задачи обработчику. Устойчивый хост связывает приём команды таймера с продвижением расписания в одной транзакции.',
            'crates/tokio/src/jobs.rs',
          ],
        ],
        files: [
          'crates/tokio/src/polling.rs',
          'crates/tokio/src/telemetry.rs',
          'crates/testing/tests/rig.rs',
        ],
        flows: ['telegram', 'schedule'],
        proof: 'queues',
      },
      {
        id: 'core',
        title: 'Ядро',
        sub: 'relega-core',
        icon: 'core',
        summary:
          'Приложение описывает событие, состояние и правила перехода. Одна программа обслуживает много акторов, у каждого своё состояние.',
        points: [
          [
            'Program и Actor',
            'Actor::receive передаёт событие программе. Change::Pass передаёт управление дальше, Handled завершает ход, Set заменяет состояние. Ошибка сохраняет прежнее состояние, но уже отправленное сообщение отозвать нельзя.',
            'crates/core/src/bot.rs',
          ],
          [
            'Router, плагины, сцены и диалоги',
            'Плагины соединены в типизированную цепочку с middleware, правами и статическим выводом allowed_updates. relega-flow и relega-i18n добавляют персистентные флоу, живые диалоги с ревизией @<rev>, 9 виджетов и локализацию.',
            'crates/flow/README.md',
          ],
          [
            'Адрес и доменная команда',
            'Address задаёт пространство имён и ID сущности. Агрегат решает, принять ли Visit: decide выдаёт событие Visited или отказ, а evolve применяет факт к состоянию без ввода-вывода.',
            'crates/core/src/domain.rs',
          ],
          [
            'Сообщения и повторы',
            'Tell запрашивает приём, Ask ожидает результат, Query читает без записи, Signal допускает потерю. Идентификатор источника разделяет независимые клиенты, а повтор с изменённым телом конфликтует с квитанцией.',
            'crates/core/src/messaging.rs',
          ],
          [
            'Независимость от канала',
            'Без фич по умолчанию ядро собирается под no_std и alloc. Типы Telegram, Discord, regex и кодек CBOR подключаются отдельно. Сборка для датчика обходится без HTTP и Tokio.',
            'crates/core/README.md',
          ],
        ],
        files: [
          'crates/core/src/scene.rs',
          'crates/core/src/router.rs',
          'crates/flow/README.md',
          'crates/i18n/README.md',
          'crates/macros/README.md',
          'examples/room/src/lib.rs',
          'crates/testing/README.md',
        ],
        flows: ['telegram', 'identity', 'schedule'],
        proof: 'identity',
      },
      {
        id: 'storage',
        title: 'Хранилище',
        sub: 'relega-storage',
        icon: 'database',
        summary:
          'Хост с журналом разделяет приём команды, запись результата и внешнюю отправку. У каждой стадии своё подтверждение.',
        points: [
          [
            'Сессии и версии',
            'Store сохраняет ключ, версию схемы и состояние. Условная запись сверяет версию, а эпоха владельца защищает от устаревшего писателя.',
            'crates/storage/src/session.rs',
          ],
          [
            'Две транзакции',
            'SQLite работает с WAL и synchronous=FULL. Первая транзакция записывает вход и квитанцию. Вторая фиксирует результат, снимок и отложенные действия вместе.',
            'crates/sqlite/src/durable.rs',
          ],
          [
            'Исходящие действия',
            'Перед отправкой диспетчер резервирует действие из outbox. Потеря ответа после неидемпотентной операции оставляет Unknown. Зависимые действия ждут сверки.',
            'crates/storage/src/durable.rs',
          ],
          [
            'Поток фактов и восстановление',
            'Каждая подписка хранит свой курсор и подтверждает непрерывный префикс. Если история сжата, Gap требует совместимого снимка.',
            'crates/storage/src/event_sourcing.rs',
          ],
          [
            'Задачи и процессы',
            'Для возобновления процесса хранят имя шага и данные. Ожидание освобождает актор; следующая команда или таймер продолжает процесс.',
            'crates/storage/src/workflow.rs',
          ],
          [
            'PostgreSQL и Redis/Valkey',
            'PostgreSQL реализует KeyValueStore и транзакционный DurableHost (с краш-тестами), а Redis и Valkey дают атомарный Lua CAS и нативный TTL.',
            'crates/postgres/src/lib.rs',
          ],
        ],
        files: [
          'crates/redis/src/lib.rs',
          'crates/storage/src/schedule.rs',
          'crates/storage/src/dedup.rs',
          'docs/messaging.md',
          'docs/storage.md',
        ],
        flows: ['durable', 'unknown', 'web', 'schedule'],
        proof: 'commit',
      },
      {
        id: 'cluster',
        title: 'Кластер',
        sub: 'relega-cluster',
        icon: 'network',
        summary:
          'Реплицируемый журнал задаёт порядок команд и владельца ключа. В конфигурации из трёх голосующих узлов для решения нужны два.',
        points: [
          [
            'Протокол и драйвер',
            'Replica::step синхронно принимает событие и возвращает действия. В симуляции их исполняет Network. В живом кластере драйвер cluster-net обслуживает TCP, mTLS, диск и таймеры.',
            'crates/cluster/src/replica.rs',
          ],
          [
            'Paxos и запись на диск',
            'Раунд собирает Promise, затем Accepted от кворума. Голосующий узел подтверждает ответ только после fsync на диск. Без большинства новое решение невозможно.',
            'crates/cluster-net/src/disk.rs',
          ],
          [
            'Право на ход',
            'SWIM обнаруживает узлы, HRW ранжирует кандидатов. Только зафиксированный Claim даёт право работать. Обработчик вычисляет результат вне протокола и предлагает Finish.',
            'crates/cluster-net/src/placement.rs',
          ],
          [
            'Смена владельца',
            'Drain останавливает запуск новых ходов у прежнего владельца, Activate передаёт право с новой эпохой. При аварии Recover ограждает старые билеты.',
            'crates/cluster/src/chat.rs',
          ],
          [
            'Доставка вне кластера',
            'DiskClaimLog фиксирует попытку перед вызовом получателя по DeliveryId(key, seq, idx). Получатель без защиты от дублей требует сверки при потере ответа.',
            'crates/cluster-net/src/delivery.rs',
          ],
        ],
        files: [
          'crates/cluster/tests/reconfig_and_compaction.rs',
          'crates/cluster-net/src/node.rs',
          'crates/cluster-telegram/src/lib.rs',
          'crates/cluster/src/sim.rs',
          'specs/tla/README.md',
          'docs/cluster.md',
        ],
        flows: ['quorum', 'handoff', 'unknown'],
        proof: 'votes',
      },
    ],
    modes: [
      {
        id: 'local',
        title: 'Локальный актор',
        icon: 'laptop',
        layers: ['channels', 'runtime', 'core'],
        flow: 'telegram',
        summary:
          'Для диалога, которому достаточно памяти процесса. Один Registry хранит отдельную очередь и состояние на каждый активный ключ.',
        notes: [
          [
            'Кто принимает решение',
            'Вызов Actor::receive возможен напрямую. При работе через Tokio события одного ключа идут по порядку, другие ключи выполняются параллельно.',
          ],
          [
            'Что переживёт сбой',
            'Состояние переживает смену соединения, пока жив актор. Перезапуск процесса очищает память. Прямой вызов внешнего API мог уже сработать.',
          ],
        ],
      },
      {
        id: 'durable',
        title: 'Хост с SQLite',
        icon: 'database',
        layers: ['channels', 'core', 'storage'],
        flow: 'durable',
        summary:
          'Для одного процесса, которому нужно продолжить работу после перезапуска. Устойчивый приём и сохранение результата идут в двух транзакциях.',
        notes: [
          [
            'Кто принимает решение',
            'Приложение вычисляет переход по сохранённому входу и снимку. SqliteDurableHost записывает результат и очередь внешних действий до отправки.',
          ],
          [
            'Что переживёт сбой',
            'Сохраняются вход, квитанция, версия состояния и незавершённые эффекты. Если получатель мог принять отправку, её судьбу выясняют отдельно.',
          ],
        ],
      },
      {
        id: 'replicated',
        title: 'Кластер',
        icon: 'network',
        layers: ['channels', 'core', 'cluster'],
        flow: 'handoff',
        summary:
          'Для нескольких процессов с общим реплицируемым журналом. Записи по ключу упорядочивает кворум, а переход вычисляет назначенный обработчик.',
        notes: [
          [
            'Кто принимает решение',
            'Протокол выдаёт право на ход в конкретной эпохе. Обработчик применяет правила приложения и предлагает журналу зафиксировать результат.',
          ],
          [
            'Что переживёт сбой',
            'Снимок, очередь и отложенные действия доступны следующему владельцу. При потере большинства запись останавливается.',
          ],
        ],
      },
      {
        id: 'device',
        title: 'Устройство ESP32',
        icon: 'chip',
        layers: ['channels', 'core'],
        flow: 'device',
        summary:
          'Для автономного устройства, которому нужны локальные решения без Tokio. Контроллер владеет показаниями, а сервер хранит желаемую конфигурацию.',
        notes: [
          [
            'Кто принимает решение',
            'Локальный Entity последовательно применяет команды и держит последний результат и один неподтверждённый факт.',
          ],
          [
            'Что переживёт сбой',
            'Отдельный FlashStore чередует два слота и сверяет CRC32. Отключение питания проверено на модели памяти; испытания на физической плате идут отдельно.',
          ],
        ],
      },
    ],
    flows: [
      {
        id: 'telegram',
        title: 'Сообщение в Telegram',
        proof: 'scene',
        steps: [
          ['channels', 'Приходит команда /name', 'В личном чате пользователь начинает регистрацию. Клиент получает Update через getUpdates. Адаптер читает текст и определяет, куда отправить ответ.', 'getUpdates → Update'],
          ['runtime', 'Выбирается очередь', 'По умолчанию ключ складывается из чата и отправителя. Registry ставит событие в очередь этого ключа. Ticket подтверждает приём в память.', '(chat, sender) → Registry'],
          ['core', 'Актор выполняет ход', 'Actor вызывает общую программу. Плагин передаёт текст в Profile::step. Состояние Idle и команда /name дают следующий шаг Name и вопрос пользователю.', 'Idle + /name → Name'],
          ['channels', 'Плагин отправляет вопрос', 'Telegram-плагин вызывает SendMessage с текстом «What is your name?». В прямом режиме внешний вызов происходит внутри обработки.', 'SendMessage → Bot API'],
          ['core', 'Меняется состояние', 'После успешной обработки Change::Set заменяет состояние. Следующий текст от того же пользователя попадёт в шаг ввода имени. При ошибке состояние останется прежним.', 'Change::Set(Profile::Name)'],
          ['runtime', 'Очередь идёт дальше', 'Можно обработать следующий вход того же ключа. При polling смещение подтверждает приём обновлений, но не доказывает прочтение.', 'Ticket → Outcome'],
        ],
      },
      {
        id: 'durable',
        title: 'Вебхук и запись в SQLite',
        proof: 'webhook',
        steps: [
          ['channels', 'Axum получает запрос', 'В режиме Logged адаптер проверяет секрет вебхука, размер и формат тела запроса. Невалидный запрос не доходит до обработчика.', 'POST → Update'],
          ['storage', 'Фиксируется вход', 'Первая транзакция сохраняет вход и квитанцию. Повтор с тем же ID находит прежний результат. Сбой после фиксации сохраняет команду для обработки.', 'Tx1 · admit'],
          ['channels', 'Telegram получает 200', 'Успешный HTTP-ответ разрешён после записи. Отправка метода Bot API в теле ответа для Logged отключена.', 'HTTP 200 · принято'],
          ['core', 'Программа решает', 'Обработчик получает следующий вход и снимок. Он вычисляет изменение состояния и описывает, что следует отправить после записи.', 'input + snapshot → decision'],
          ['storage', 'Фиксируется результат', 'Вторая транзакция сохраняет результат, новое состояние и отложенные действия вместе. Повтор входа не породит новый ход в окне дедупликации.', 'Tx2 · complete_turn'],
          ['channels', 'Ответ уходит отдельно', 'Диспетчер берёт действие из outbox. Внешний получатель подтверждает конкретную отправку, после чего хост отмечает её результат.', 'outbox → Delivered'],
        ],
      },
      {
        id: 'unknown',
        title: 'Потерянный ответ',
        proof: 'commit',
        steps: [
          ['storage', 'Результат уже сохранён', 'Команда завершена. Первое действие в исходящей очереди готово к отправке. Квитанция команды и статус действия независимы.', 'Committed · outbox[0]'],
          ['storage', 'Отправка резервируется', 'Хост фиксирует попытку до обращения к получателю. Это оставляет след даже при аварийном завершении процесса.', 'claim_next_effect'],
          ['channels', 'Связь обрывается', 'Получатель мог выполнить действие, но ответ потерялся. Повтор без защиты от дублей способен создать второй заказ или сообщение.', 'send → timeout'],
          ['storage', 'Очередь ждёт сверки', 'Неопределённая неидемпотентная отправка получает статус Unknown. Зависимые действия этого ключа остановлены, остальные ключи продолжают работу.', 'Unknown → BlockedByUnknown'],
          ['storage', 'Проверяется получатель', 'Если у получателя нашлась запись о доставке, уполномоченный обработчик подтверждает результат и освобождает очередь.', 'reconcile_unknown → Delivered'],
        ],
      },
      {
        id: 'web',
        title: 'Возврат в WebRooms',
        proof: 'rooms',
        steps: [
          ['channels', 'Браузер подключается снова', 'Сервер проверяет сессию, Origin и членство в комнате. Клиент сообщает последнюю подтверждённую позицию в протоколе WebSocket v2.', 'v = 2 · last_cursor'],
          ['core', 'Выбирается адрес', 'Общая комната и личный диалог участника имеют разные адреса. Переподключение меняет сокет, но оставляет адрес прежним.', 'room ≠ (room, user)'],
          ['storage', 'Читаются пропущенные факты', 'Сервер выбирает записи после курсора. Позиция потока меняется только для опубликованных фактов.', 'poll_subscription'],
          ['channels', 'Сначала история, затем эфир', 'Если нужные факты доступны, браузер получает пропущенное перед новыми сообщениями. Подтверждение продвигает только непрерывный префикс.', 'replay → live'],
          ['storage', 'Если история сократилась', 'При слишком старом курсоре сервер возвращает Gap. Для возобновления нужен совместимый снимок и актуальная позиция.', 'Gap → resync_required'],
        ],
      },
      {
        id: 'identity',
        title: 'Два источника и один ID',
        proof: 'identity',
        steps: [
          ['channels', 'Два счётчика отправляют Visit', 'Датчики A и B независимо присвоили первой команде номер 1. В обоих случаях адрес назначения указывает на одну комнату.', 'A / 1 · B / 1'],
          ['core', 'Учитывается отправитель', 'Область квитанции включает идентичность источника. Команды различны; агрегат принимает оба визита и применяет два события Visited.', '0 → 1 → 2'],
          ['core', 'Первый датчик повторяет запрос', 'Сообщение A / 1 с тем же содержимым находит квитанцию. Если изменить неизменяемые поля, хост сообщит о конфликте.', 'A / 1 → duplicate'],
          ['core', 'Значение остаётся прежним', 'После трёх отправок в комнате два посещения. Истечение таймаута у вызывающего завершает ожидание, но не отменяет принятый запрос.', 'Query → 2'],
        ],
      },
      {
        id: 'quorum',
        title: 'Решение кворума',
        proof: 'votes',
        steps: [
          ['cluster', 'Начинается раунд', 'Для позиции журнала инициатор выбирает номер раунда и рассылает Prepare. Протокол выдаёт действия, сетью занимается драйвер.', 'Prepare → 3 узла'],
          ['cluster', 'Записываются обещания', 'Узел фиксирует обещание на диске через fsync перед зависимым ответом. В Promise он сообщает о ранее принятом значении, если оно есть.', 'fsync → Promise'],
          ['cluster', 'Выбирается значение', 'Собрав большинство, инициатор учитывает ранее принятое значение с наибольшим номером раунда, затем рассылает Accept.', '2 из 3 → Accept'],
          ['cluster', 'Голоса становятся устойчивыми', 'Реплики записывают голоса до Accepted. Большинство за одно значение объявляет решение; применяется непрерывная часть журнала.', 'Accepted × 2 → Decided'],
          ['cluster', 'При потере большинства', 'Один из трёх узлов не завершит новое решение самостоятельно. После восстановления связи отставшая реплика догоняет журнал.', '1 из 3 · нет кворума'],
        ],
      },
      {
        id: 'handoff',
        title: 'Смена владельца',
        proof: 'handoff',
        steps: [
          ['cluster', 'Узел A владеет ключом', 'Claim зафиксирован в журнале. Старый обработчик начал ход в первой эпохе. Владение задаётся журналом, а не проверкой доступности.', 'Claim → Begin · epoch 1'],
          ['cluster', 'Начинается перенос', 'Drain останавливает запуск новых ходов у A, входы продолжают приниматься. При штатном переносе следом срабатывает Activate.', 'Drain(A → B)'],
          ['cluster', 'Прежний узел падает', 'A не успевает завершить ход. Кворум фиксирует Recover и новую эпоху для B. Запоздалый Finish первой эпохи отклоняется как Stale.', 'Finish(1) → Stale'],
          ['core', 'Новый обработчик продолжает', 'B читает зафиксированный снимок и незавершённый вход. Программа вычисляет переход заново, без переноса задач и сокетов.', 'Begin(2) → decision'],
          ['cluster', 'Результат фиксируется один раз', 'Finish с действующим билетом записывает снимок и действия. Доставка действий учитывается отдельно.', 'Finish(2) → snapshot + effects'],
        ],
      },
      {
        id: 'schedule',
        title: 'Таймер и отмена',
        proof: 'schedule',
        steps: [
          ['runtime', 'Наступает дедлайн', 'Планировщик видит задачу с ближайшим сроком. В то же время пользователь пытается её отменить.', 'due ↔ cancel'],
          ['storage', 'Побеждает одна операция', 'При атомарном запуске приём команды и перенос срока записываются в одной транзакции. Если первой зафиксирована отмена, команда не появится.', 'admit + advance'],
          ['core', 'Процесс продолжает шаг', 'Программа загружает имя шага и данные процесса без сохранённого Future. Повтор сопоставляется с тем же срабатыванием.', 'WorkflowMachine → step'],
          ['storage', 'После сбоя', 'Новый процесс находит принятый вход или его результат без дублирования запуска.', 'restart → resume'],
        ],
      },
      {
        id: 'device',
        title: 'ESP32 и MQTT',
        proof: 'mqtt',
        steps: [
          ['core', 'Появляется наблюдение', 'Локальный агрегат применяет команду и получает факт. Пока он ожидает подтверждения, у Entity нет места для следующего факта.', 'Visit → Visited'],
          ['channels', 'Готовится пакет', 'Движок проверяет размер CBOR и MQTT. FlashStore пишет в неактивный слот и сверяет контрольную сумму CRC32.', 'CBOR → FlashStore'],
          ['channels', 'Брокер подтверждает приём', 'PUBLISH с QoS 1 получает PUBACK. Это подтверждает транспортную стадию, а не обработку приложением.', 'PUBLISH → PUBACK'],
          ['channels', 'Отвечает приложение', 'Для завершения операции нужен WireFrame::Ack. При восстановлении важен прежний ID.', 'WireFrame::Ack'],
        ],
      },
      {
        id: 'discord',
        title: 'Взаимодействие в Discord',
        proof: 'discord',
        steps: [
          ['channels', 'Gateway присылает событие', 'Адаптер распознаёт MESSAGE_CREATE или INTERACTION_CREATE. Ответ на кнопку и сообщение в канале адресуются по-разному.', 'Gateway → DiscordEvent'],
          ['channels', 'Вычисляется ключ', 'В группе ключ включает сервер, канал и пользователя. Для общего состояния выбирается пара сервера и канала.', 'GuildMember · ReplyTarget'],
          ['core', 'Продолжается регистрация', 'Текст получает та же сцена Profile, что и в Telegram. Подтверждение словом yes переводит Confirm в Saved.', 'Confirm + yes → Saved'],
          ['storage', 'Фиксируется исходящее действие', 'В режиме durable результат и действие записываются в SQLite. Повторный ID возвращает сохранённый результат.', 'SqliteDurableHost → outbox'],
          ['channels', 'Доставляется ответ', 'Тип ReplyTarget определяет вызов HTTP. При потере подтверждения исход остаётся неопределённым.', 'ReplyTarget → HTTP'],
        ],
      },
    ],
    checks: [
      makeCheck('scene', 'Регистрация в Telegram', 'Общая сцена для независимых акторов, отказ API и отмена во время отправки без настоящего бота.', 'tests/scenes.rs', '--test scenes', 8),
      makeCheck('ingress', 'Входящий вебхук', 'Секрет, ограничения тела, ошибки HTTP и режим обработки Axum.', 'crates/axum/tests/webhook.rs', 'axum --test webhook', 5),
      makeCheck('poll', 'Long polling', 'Локальный HTTP-сервер проверяет опрос Telegram и передачу обновлений обработчикам.', 'crates/tokio/tests/poll_http.rs', 'tokio --test poll_http', 4),
      makeCheck('client', 'Повтор запроса клиента', 'Порядок преобразований запроса, правила повтора и обработка ошибок транспорта.', 'crates/telegram-client/tests/middleware_retry.rs', 'telegram-client --test middleware_retry', 8),
      makeCheck('queues', 'Очереди по ключу', 'Порядок FIFO, отказ при переполнении и независимый прогресс другой очереди.', 'crates/tokio/tests/events.rs', 'tokio --test events', 2),
      makeCheck('supervision', 'Перезапуск и карантин', 'Бюджет перезапусков, доступность соседних ключей и состояние хоста.', 'crates/tokio/tests/supervision.rs', 'tokio --test supervision', 8),
      makeCheck('identity', 'Идентичность команды', 'Одинаковые номера команд у разных источников, повтор, конфликт и границы операций.', 'crates/core/tests/messaging.rs', 'core --test messaging', 5),
      makeCheck('store', 'Версии и сессии', 'Условные записи в SQLite, восстановление регистрации, защита от устаревшего владельца и журнал ошибок.', 'crates/sqlite/tests/sqlite_kv.rs', 'sqlite --test sqlite_kv', 3),
      makeCheck('webhook', 'Вебхук с журналом', 'Задержка записи, остановка процесса и восстановление отправки из outbox.', 'crates/sqlite/tests/webhook_durable.rs', 'sqlite --test webhook_durable', 1),
      makeCheck('commit', 'Приём, отправка и подписки', 'Сбои на границах транзакций, Unknown, независимые курсоры и восстановление после Gap.', 'crates/sqlite/tests/durable_turns.rs', 'sqlite --test durable_turns', 8),
      makeCheck('schedule', 'Таймер против отмены', 'Искусственные часы, сбой между операциями и атомарный приём команды таймера.', 'crates/sqlite/tests/schedules.rs', 'sqlite --test schedules', 4),
      makeCheck('replay', 'Состояние из журнала', 'Полная история и снимок с хвостом событий, конфликт версий и восстановление при прерывании сжатия.', 'crates/sqlite/tests/event_sourcing.rs', 'sqlite --test event_sourcing', 3),
      makeCheck('mqtt', 'MQTT и память устройства', 'Обмен MQTT, подтверждения и проверка возможностей на хосте (испытания на плате идут отдельно).', 'crates/device/tests/mqtt5_and_cross_version.rs', 'device --test mqtt5_and_cross_version', 5),
      makeCheck('discord', 'Discord и потеря ответа', 'Подготовленные события, адрес ответа, переподключение и SQLite.', 'examples/discord/src/tests.rs', 'discord --features durable --bin relega-discord', 4),
      makeCheck('webchat', 'Смена соединения WebChat', 'Повторное подключение, одновременные соединения, фильтрация фреймов и разделение диалогов.', 'examples/webchat/src/tests.rs', 'webchat --bin relega-webchat', 4),
      makeCheck('wire', 'Смена реплик на диске', 'Рост с трёх до пяти узлов, чанковый снимок и авария процесса во время сжатия.', 'crates/cluster-net/tests/reconfig_and_compaction.rs', 'cluster-net --test reconfig_and_compaction', 6),
      makeCheck('joint', 'Перенос и сжатие журнала', 'Смена состава с двойным большинством и восстановление из снимка в симуляторе.', 'crates/cluster/tests/reconfig_and_compaction.rs', 'cluster --test reconfig_and_compaction', 3),
      makeCheck('rooms', 'История WebRooms', 'Повтор команды после рестарта, отзыв доступа, разрыв курсора и перенос между шлюзами.', 'examples/webrooms/src/tests.rs', 'webrooms --features durable --tests', 10),
      makeCheck('votes', 'Кворум и запись на диск', 'Три локальных узла, потеря большинства, перезапуск и догоняющая репликация.', 'crates/cluster-net/tests/disk_and_quorum.rs', 'cluster-net --test disk_and_quorum', 6),
      makeCheck('handoff', 'Передача ключа', 'Смена владельца, возврат к прежнему узлу и гонка завершения с восстановлением.', 'crates/cluster-net/tests/network_and_handoff.rs', 'cluster-net --test network_and_handoff', 5),
      makeCheck('external', 'Доставка из кластера', 'Отправка после переноса, устранение дублей, два шлюза и ручная сверка.', 'crates/cluster-net/tests/external_delivery.rs', 'cluster-net --test external_delivery', 3),
      makeCheck('distributed', 'Сбои на узлах', 'Разрыв связей, проверка согласованности истории операций и сверка с трассой TLA+.', 'crates/cluster-net/tests/distributed_verification.rs', 'cluster-net --test distributed_verification', 5),
      makeCheck('process', 'Долгий процесс', 'Бронирование, повтор подтверждения и компенсация в кластере.', 'crates/cluster-net/tests/workflows_and_handoff.rs', 'cluster-net --test workflows_and_handoff', 3),
    ],
    exchanges: {
      telegram: {
        actors: ['Telegram', 'Адаптер', 'Registry', 'Программа'],
        arrows: [
          [0, 1, 'Update /name'],
          [1, 2, 'dispatch'],
          [2, 3, 'Actor::receive'],
          [3, 0, 'SendMessage'],
          [3, 2, 'Change::Set'],
          [2, 1, 'Outcome'],
        ],
      },
      durable: {
        actors: ['Telegram', 'Axum', 'Хост', 'Программа'],
        arrows: [
          [0, 1, 'POST'],
          [1, 2, 'admit'],
          [1, 0, 'HTTP 200'],
          [2, 3, 'Вход и снимок'],
          [3, 2, 'complete_turn'],
          [2, 0, 'Отправка из outbox'],
        ],
      },
      unknown: {
        actors: ['Программа', 'Хост', 'Диспетчер', 'Получатель'],
        arrows: [
          [0, 1, 'Результат'],
          [2, 1, 'Резерв'],
          [2, 3, 'Нет ответа'],
          [2, 1, 'Unknown'],
          [2, 1, 'Сверка'],
        ],
      },
      web: {
        actors: ['Браузер', 'Шлюз', 'Хост'],
        arrows: [
          [0, 1, 'last_cursor'],
          [1, 2, 'Адрес и права'],
          [2, 1, 'Факты за курсором'],
          [1, 0, 'replay → live'],
          [2, 1, 'Разрыв · Gap'],
        ],
      },
      identity: {
        actors: ['Датчик A', 'Датчик B', 'Хост', 'Комната'],
        arrows: [
          [0, 2, 'Visit · A / 1'],
          [1, 2, 'Visit · B / 1'],
          [0, 2, 'Повтор A / 1'],
          [3, 2, 'Счётчик = 2'],
        ],
      },
      quorum: {
        actors: ['Инициатор', 'Узлы', 'Диски'],
        arrows: [
          [0, 1, 'Prepare'],
          [1, 2, 'Запись обещания'],
          [0, 1, 'Accept'],
          [1, 0, 'Accepted × 2'],
          [1, 0, 'При сбое · 1 голос'],
        ],
      },
      handoff: {
        actors: ['Узел A', 'Журнал', 'Узел B', 'Программа'],
        arrows: [
          [0, 1, 'Begin · 1'],
          [0, 1, 'Drain'],
          [2, 1, 'Recover'],
          [2, 3, 'Новый ход'],
          [2, 1, 'Finish · 2'],
        ],
      },
      schedule: {
        actors: ['Планировщик', 'Хост', 'Программа'],
        arrows: [
          [0, 1, 'Срок наступил'],
          [1, 0, 'Приём подтверждён'],
          [1, 2, 'Команда таймера'],
          [1, 2, 'После перезапуска'],
        ],
      },
      device: {
        actors: ['Датчик', 'Устройство', 'Брокер', 'Приложение'],
        arrows: [
          [0, 1, 'Visit'],
          [1, 2, 'PUBLISH'],
          [2, 1, 'PUBACK'],
          [3, 1, 'WireFrame::Ack'],
        ],
      },
      discord: {
        actors: ['Discord', 'Адаптер', 'Программа', 'SQLite'],
        arrows: [
          [0, 1, 'Gateway'],
          [1, 2, 'Ключ и текст'],
          [2, 1, 'Переход'],
          [1, 3, 'Сохранение'],
          [1, 0, 'Ответ HTTP'],
        ],
      },
    },
  },
};
