import type { Locale } from './site';

export type LessonId =
  | 'echo'
  | 'unique-ids'
  | 'broadcast'
  | 'g-counter'
  | 'kafka-log'
  | 'transactions';

export interface CourseLesson {
  id: LessonId;
  num: string;
  title: string;
  shortTitle: string;
  tagline: string;
  capBadge: string;
  maelstromRef: string;
  theory: string[];
  experiment: string;
  protocolJson: string;
  relegaCodeTitle: string;
  relegaCode: string;
  primaryAction: string;
  secondaryAction?: string;
}

export interface CourseLocaleBundle {
  metaTitle: string;
  metaDescription: string;
  heroStamp: string;
  heroTitle: string;
  heroLead: string;
  heroCaption: string;
  ui: {
    lessonsHeading: string;
    simHeading: string;
    splitBtn: string;
    healBtn: string;
    resetBtn: string;
    nodeClickHint: string;
    modeAvail: string;
    modeStrict: string;
    statNodes: string;
    statMsgs: string;
    statPartition: string;
    statInvariant: string;
    partitionOff: string;
    partitionOn: string;
    experimentLabel: string;
    protocolLabel: string;
    relegaLabel: string;
    nodeStateLabel: string;
    wireLogLabel: string;
    prevLesson: string;
    nextLesson: string;
    openArch: string;
    openDocs: string;
  };
  lessons: CourseLesson[];
}

export const COURSE_DATA: Record<Locale, CourseLocaleBundle> = {
  ru: {
    metaTitle: 'Практикум по распределённым системам — Relega',
    metaDescription:
      'Интерактивный практикум по распределённым сетям на 6 живых стендах в браузере: акторы, разрыв сети, госсип, CRDT, реплицируемый журнал Paxos и теорема CAP.',
    heroStamp: 'ИНТЕРАКТИВНЫЙ ПРАКТИКУМ · 6 СТЕНДОВ В БРАУЗЕРЕ',
    heroTitle: 'Курс распределённых систем',
    heroLead:
      'Шесть практических задач поверх живого симулятора кластера из 5 узлов (`n0`–`n4`). Переключайте рубильник сетевого разрыва, роняйте узлы кликом, наблюдайте летящие и потерянные пакеты и сравнивайте итоговую согласованность CRDT со строгим Paxos-кворумом Relega.',
    heroCaption:
      'FIG. 08 — Распределённый кворум: два узла держат большинство, пока механический рубильник изолирует третий узел за линией разрыва сети.',
    ui: {
      lessonsHeading: '6 уроков практикума',
      simHeading: 'Интерактивная сеть кластера',
      splitBtn: 'Разорвать сеть (Partition)',
      healBtn: 'Восстановить сеть (Heal)',
      resetBtn: 'Сброс',
      nodeClickHint: 'Нажмите на любой узел на схеме, чтобы уронить или перезапустить его',
      modeAvail: 'Режим: Total Availability (AP)',
      modeStrict: 'Режим: Strict Serializable (CP / Paxos)',
      statNodes: 'Узлы онлайн',
      statMsgs: 'Пакетов в сети',
      statPartition: 'Топология',
      statInvariant: 'Статус инварианта',
      partitionOff: 'СВЯЗНАЯ СЕТЬ',
      partitionOn: 'РАЗРЫВ {n0,n1} ∥ {n2,n3,n4}',
      experimentLabel: 'Попробуйте сломать систему',
      protocolLabel: 'Сетевой конверт протокола',
      relegaLabel: 'Как это устроено в Relega (Rust)',
      nodeStateLabel: 'Состояние узлов кластера',
      wireLogLabel: 'Журнал сетевых пакетов',
      prevLesson: 'Предыдущий урок',
      nextLesson: 'Следующий урок',
      openArch: 'Перейти в раздел «Архитектура»',
      openDocs: 'Документация по кластерам',
    },
    lessons: [
      {
        id: 'echo',
        num: '01',
        title: 'Эхо-узел и конверты протокола',
        shortTitle: 'Echo',
        tagline:
          'Инициализация узла, корреляция `msg_id` → `in_reply_to` и детерминированный шаг актора без сокетов.',
        capBadge: 'БАЗОВЫЙ RPC · SANS-I/O',
        maelstromRef: 'Урок 01 · Протокол узла',
        theory: [
          'Любая распределённая система начинается с явного протокола обмена сообщениями. Узел принимает типизированные JSON-конверты с полями отправителя (`src`), получателя (`dest`) и идентификатора запроса (`msg_id`).',
          'Ключевой принцип архитектуры Relega (Sans-I/O) — отделить логику обработки пакета от сетевого транспорта. Актор синхронно принимает одно событие, обновляет локальное состояние и возвращает список исходящих конвертов с полем `in_reply_to`.',
        ],
        experiment:
          'Нажмите «Отправить echo» несколько раз, затем кликните по узлу `n0` прямо на схеме, чтобы уронить его (`SIGKILL`) и увидеть, как клиентский пакет теряется без ретраев.',
        protocolJson: `{
  "src": "c1",
  "dest": "n0",
  "body": { "type": "echo", "msg_id": 1, "echo": "hello" }
}
// Ответ узла n0:
{
  "src": "n0",
  "dest": "c1",
  "body": {
    "type": "echo_ok",
    "msg_id": 1,
    "in_reply_to": 1,
    "echo": "hello"
  }
}`,
        relegaCodeTitle: 'echo_actor.rs',
        relegaCode: `// Чистый детерминированный актор без сокетов и Tokio
fn step(
    node: NodeId,
    seq: &mut u64,
    env: Envelope,
) -> Vec<Envelope> {
    match env.body {
        Body::Echo { msg_id, echo } => {
            *seq += 1;
            vec![env.reply(node, Body::EchoOk {
                msg_id: *seq,
                in_reply_to: msg_id,
                echo,
            })]
        }
        _ => vec![],
    }
}`,
        primaryAction: 'Отправить echo(c1 → n0)',
      },
      {
        id: 'unique-ids',
        num: '02',
        title: 'Глобально уникальные ID без координатора',
        shortTitle: 'Unique IDs',
        tagline:
          'Почему центральный счётчик встаёт при разрыве сети и как работают локальные кортежи `(node, boot, seq)`.',
        capBadge: 'TOTAL AVAILABILITY (AP)',
        maelstromRef: 'Урок 02 · Автономные ID',
        theory: [
          'Если все узлы ходят за следующим номером в одну общую базу данных, то малейший разрыв сети (`partition`) парализует половину кластера.',
          'Решение без координации: разбить пространство ключей по узлам. Композиция `(node_id, boot_epoch, local_seq)` — как в Snowflake или `Worker { node, boot }` в Relega — даёт 100% глобальную уникальность даже в полностью изолированных сегментах сети.',
        ],
        experiment:
          'Нажмите «Разорвать сеть», а затем 4–5 раз нажмите «Сгенерировать ID». Убедитесь, что обе изолированные половины выдают уникальные идентификаторы без конфликтов и без межузлового трафика.',
        protocolJson: `// Запрос на любой доступный узел:
{
  "src": "c4",
  "dest": "n3",
  "body": { "type": "generate", "msg_id": 7 }
}
// Локальный ответ без координации:
{
  "src": "n3",
  "dest": "c4",
  "body": { "type": "generate_ok", "id": "n3-e1-007" }
}`,
        relegaCodeTitle: 'worker_id.rs',
        relegaCode: `// В relega-cluster каждый запуск получает свежую эпоху boot
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct UniqueId {
    pub node: NodeId, // стабильный ID машины
    pub boot: u64,    // монотонный счётчик запусков
    pub seq: u64,     // локальный счётчик внутри актора
}`,
        primaryAction: 'Сгенерировать ID на случайных узлах',
      },
      {
        id: 'broadcast',
        num: '03',
        title: 'Рассылка, Gossip и заживление после разрыва',
        shortTitle: 'Broadcast',
        tagline:
          'Распространение сообщений по топологии, буферы ретраев и антиэнтропийное заживление после `partition`.',
        capBadge: 'EVENTUAL CONSISTENCY',
        maelstromRef: 'Урок 03 · Gossip & Healing',
        theory: [
          'Клиент отправляет значение через `broadcast` на любой узел, а последующий `read` на любом другом узле должен в итоге вернуть полное множество всех сообщений кластера.',
          'Пока сеть цела, достаточно пересылать новые значения соседям (`gossip`) и запоминать виденные ID в `self.seen`, чтобы не зациклить шторм. Но при разрыве сети пакеты теряются: узлы держат очередь неподтверждённых соседей и периодически сверяют разницу множеств до получения `gossip_ok`.',
        ],
        experiment:
          '1) Нажмите «Разорвать сеть». 2) Отправьте `broadcast` в левый узел `n0` и в правый `n3` — сегменты разойдутся. 3) Нажмите «Восстановить сеть» и наблюдайте, как антиэнтропийный gossip донесёт недостающие значения на все 5 узлов.',
        protocolJson: `{ "type": "broadcast", "message": 42 }

// Межузловой gossip с подтверждением:
{
  "from": "n0", "to": "n1",
  "type": "gossip", "values": [42, 77]
}
{ "from": "n1", "to": "n0", "type": "gossip_ok" }`,
        relegaCodeTitle: 'gossip_actor.rs',
        relegaCode: `// Идемпотентный gossip: дубликаты отсекает seen
fn on_gossip(
    &mut self,
    from: NodeId,
    vals: &[u64],
) -> Vec<Action> {
    let fresh: Vec<u64> = vals
        .iter()
        .copied()
        .filter(|&v| self.seen.insert(v))
        .collect();
    if fresh.is_empty() {
        return vec![];
    }
    self.peers_except(from)
        .map(|p| {
            let msg = Msg::Gossip(fresh.clone());
            Action::Send(p, msg)
        })
        .collect()
}`,
        primaryAction: 'Broadcast в левый узел (n0)',
        secondaryAction: 'Broadcast в правый узел (n3)',
      },
      {
        id: 'g-counter',
        num: '04',
        title: 'Бесконфликтный счётчик (CRDT G-Counter)',
        shortTitle: 'G-Counter',
        tagline:
          'Почему наивный `read → +1 → write` теряет инкременты при разрыве, а векторный CRDT сходится всегда.',
        capBadge: 'CRDT · STRONG EVENTUAL',
        maelstromRef: 'Урок 04 · CRDT-вектор',
        theory: [
          'Если хранить счётчик одним числом и делать `read → +delta → write`, два параллельных узла во время разрыва сети перезапишут вклады друг друга — часть инкрементов исчезнет навсегда.',
          'Бесконфликтный `CRDT G-Counter` хранит вектор локальных сумм по каждому узлу: `{ n0: 5, n1: 0, n2: 0, n3: 3, n4: 0 }`. Каждый узел увеличивает только свою ячейку, а слияние `merge(a, b)` берёт покомпонентный `max(a[i], b[i])` — операция коммутативна, ассоциативна и идемпотентна при любом порядке и дублях пакетов.',
        ],
        experiment:
          'Нажмите «Разорвать сеть», добавьте `+5` на левом узле `n0` и `+3` на правом `n3`. Левый сегмент покажет сумму `5`, правый — `3`. Нажмите «Восстановить сеть»: после слияния векторов все 5 узлов сойдутся ровно к `8`.',
        protocolJson: `// Векторы до слияния (в разных сегментах):
{ "n0": { "n0": 5, "n1": 0, "n2": 0, "n3": 0, "n4": 0 }, "sum": 5 }
{ "n3": { "n0": 0, "n1": 0, "n2": 0, "n3": 3, "n4": 0 }, "sum": 3 }

// После merge(a, b) = element-wise max:
{ "all": { "n0": 5, "n1": 0, "n2": 0, "n3": 3, "n4": 0 }, "sum": 8 }`,
        relegaCodeTitle: 'g_counter_crdt.rs',
        relegaCode: `// Чистый CRDT G-Counter: устойчив к дублям и перестановке
pub struct GCounter([u64; 5]);

impl GCounter {
    pub fn add(&mut self, idx: usize, delta: u64) {
        self.0[idx] += delta;
    }
    pub fn merge(&mut self, other: &Self) {
        for (a, &b) in self.0.iter_mut().zip(&other.0) {
            *a = (*a).max(b); // коммутативно и идемпотентно
        }
    }
    pub fn total(&self) -> u64 {
        self.0.iter().sum()
    }
}`,
        primaryAction: 'add(+5) на левый узел (n0)',
        secondaryAction: 'add(+3) на правый узел (n3)',
      },
      {
        id: 'kafka-log',
        num: '05',
        title: 'Реплицируемый журнал и Paxos-кворум',
        shortTitle: 'Replicated Log',
        tagline:
          'Строго монотонные смещения (`offsets`), консенсус большинства и защита от раздвоения истории.',
        capBadge: 'LINEARIZABLE (CP / PAXOS)',
        maelstromRef: 'Урок 05 · Лог и кворум',
        theory: [
          'В журнале событий (`send`, `poll`, `commit_offsets`) каждая запись должна получить строго уникальный возрастающий `offset` в единой истории. Здесь CRDT уже не поможет: две половины сети не имеют права обе выдать `offset #4` разным сообщениям.',
          'Для единой истории запись должна собрать кворум большинства (`> N/2` узлов, здесь `3 из 5`) — именно так работают Multi-Slot Paxos в `relega-cluster` и `DiskReplicaStore` с `fsync`. Меньшинство из 2 узлов обязано отказать в записи, не допуская split-brain.',
        ],
        experiment:
          '1) Сделайте 2 записи в целой сети (`offsets #0, #1`). 2) Нажмите «Разорвать сеть» (`{n0,n1}` против `{n2,n3,n4}`). 3) Запись в меньшинство `n0` вернёт `NO QUORUM`. 4) Запись в большинство `n3` зафиксирует `offset #2`. 5) Восстановите сеть — отстающие догонят лог.',
        protocolJson: `// Клиент добавляет запись в топик "orders":
{ "type": "send", "key": "orders", "msg": "pay#104" }

// Успех только после Paxos-кворума (>= 3 из 5 узлов):
{ "type": "send_ok", "offset": 2, "quorum": "3/5 fsync" }`,
        relegaCodeTitle: 'relega_paxos_log.rs',
        relegaCode: `// Настоящий Sans-I/O симулятор из relega-cluster
let voters = [1, 2, 3, 4, 5];
let mut net = relega_cluster::sim::Network::for_entities(
    voters, 8, 2,
);
net.propose(0, leader, Command::enqueue(key, id, payload));
// Реплика не шлёт Accepted до Event::Persisted (fsync).
// Меньшинство (2/5) физически не соберёт кворум.`,
        primaryAction: 'Append через большинство (n3)',
        secondaryAction: 'Append через меньшинство (n0)',
      },
      {
        id: 'transactions',
        num: '06',
        title: 'Транзакции, теорема CAP и уровни изоляции',
        shortTitle: 'Transactions & CAP',
        tagline:
          'Выбор между `Total Availability` (AP, слабая изоляция) и `Strict Serializability` (CP / Relega Paxos).',
        capBadge: 'CAP TRADEOFF · AP vs CP',
        maelstromRef: 'Урок 06 · CAP и изоляция',
        theory: [
          'Финальный стенд сталкивает вас напрямую с теоремой CAP: во время сетевого разрыва невозможно одновременно принимать транзакции на обеих сторонах (`Total Availability`) и сохранять строгую сериализуемость (`Strict Serializability`).',
          'В режиме `AP` оба сегмента принимают транзакции `r(x)/w(x)`, но при конфликтующих записях `x=10` и `x=20` возникают `Lost Update` и `Write Skew`. В финансовых леджерах вроде TigerBeetle и кластере Relega выбирают `CP`: меньшинство получает `abort(NoQuorum)`, зато инвариант `Σ Debits = Σ Credits` не нарушается никогда.',
        ],
        experiment:
          'Переключите тумблер между `AP` и `CP`, нажмите «Разорвать сеть» и запустите конфликтующие транзакции на левом (`x=10`) и правом (`x=20`) сегментах — сравните итог после восстановления сети.',
        protocolJson: `{
  "type": "txn",
  "ops": [ ["r", "x", null], ["w", "x", 10] ]
}
// AP: обе стороны коммитят -> конфликт x=10 vs x=20!
// CP (Paxos): меньшинство -> abort(NoQuorum), 0 аномалий.`,
        relegaCodeTitle: 'cap_isolation.rs',
        relegaCode: `// Relega делает границу согласованности явной:
// - Локальные сессии: быстрые FIFO-акторы в RAM
// - Финансовый леджер (TigerBeetle): Strict Serializability:
//   1) Команды ключа упорядочены единым Paxos-логом
//   2) Старый владелец отсечён эпохой (epoch fencing)
//   3) Баланс Σ Debits == Σ Credits держится при сбоях`,
        primaryAction: 'Txn на левом узле: w(x = 10)',
        secondaryAction: 'Txn на правом узле: w(x = 20)',
      },
    ],
  },
  en: {
    metaTitle: 'Distributed Systems Lab — Relega',
    metaDescription:
      'Interactive distributed systems course with 6 live browser cluster simulations: message actors, network partitions, gossip healing, CRDTs, replicated Paxos logs, and CAP.',
    heroStamp: 'INTERACTIVE LAB · 6 LIVE BROWSER SIMULATIONS',
    heroTitle: 'Distributed Systems Course',
    heroLead:
      'Six hands-on labs running on a live 5-node cluster (`n0`–`n4`) right in your browser. Flip the partition switch, crash nodes with a click, trace packets in flight, and contrast CRDT eventual consistency against Relega’s strict Paxos quorum.',
    heroCaption:
      'FIG. 08 — Distributed quorum mechanics: two towers hold a majority ring while a physical knife-switch breaker isolates the third across a partition line.',
    ui: {
      lessonsHeading: '6 Interactive Labs',
      simHeading: 'Live Cluster Network Simulator',
      splitBtn: 'Split Network (Partition)',
      healBtn: 'Heal Partition',
      resetBtn: 'Reset',
      nodeClickHint: 'Click any node in the topology to crash or reboot it',
      modeAvail: 'Mode: Total Availability (AP)',
      modeStrict: 'Mode: Strict Serializable (CP / Paxos)',
      statNodes: 'Nodes Online',
      statMsgs: 'Packets Sent',
      statPartition: 'Topology',
      statInvariant: 'Invariant Status',
      partitionOff: 'CONNECTED MESH',
      partitionOn: 'SPLIT {n0,n1} ∥ {n2,n3,n4}',
      experimentLabel: 'Try to break it',
      protocolLabel: 'Wire Protocol Frame',
      relegaLabel: 'How Relega implements this (Rust)',
      nodeStateLabel: 'Live Per-Node State',
      wireLogLabel: 'Network Wire Trace',
      prevLesson: 'Previous lesson',
      nextLesson: 'Next lesson',
      openArch: 'Explore Architecture & Ledgers',
      openDocs: 'Distributed Cluster Docs',
    },
    lessons: [
      {
        id: 'echo',
        num: '01',
        title: 'Echo Node & Protocol Envelopes',
        shortTitle: 'Echo',
        tagline:
          'Node initialization, `msg_id` → `in_reply_to` correlation, and deterministic I/O-free actor turns.',
        capBadge: 'CORE RPC · SANS-I/O',
        maelstromRef: 'Lesson 01 · Wire Protocol',
        theory: [
          'Every distributed protocol starts with explicit message envelopes. Nodes receive typed JSON frames carrying sender (`src`), destination (`dest`), and request correlation IDs (`msg_id`).',
          'Relega’s core Sans-I/O principle separates protocol decisions from network I/O: an actor consumes one event synchronously, updates local state, and emits outbound replies tagged with `in_reply_to`.',
        ],
        experiment:
          'Fire a few echo requests, then click node `n0` directly on the diagram to crash it (`SIGKILL`) and watch client packets drop cleanly.',
        protocolJson: `{
  "src": "c1",
  "dest": "n0",
  "body": { "type": "echo", "msg_id": 1, "echo": "hello" }
}
// Reply from n0:
{
  "src": "n0",
  "dest": "c1",
  "body": {
    "type": "echo_ok",
    "msg_id": 1,
    "in_reply_to": 1,
    "echo": "hello"
  }
}`,
        relegaCodeTitle: 'echo_actor.rs',
        relegaCode: `// Pure deterministic actor with zero sockets or Tokio
fn step(
    node: NodeId,
    seq: &mut u64,
    env: Envelope,
) -> Vec<Envelope> {
    match env.body {
        Body::Echo { msg_id, echo } => {
            *seq += 1;
            vec![env.reply(node, Body::EchoOk {
                msg_id: *seq,
                in_reply_to: msg_id,
                echo,
            })]
        }
        _ => vec![],
    }
}`,
        primaryAction: 'Send echo(c1 → n0)',
      },
      {
        id: 'unique-ids',
        num: '02',
        title: 'Coordinator-Free Unique ID Generation',
        shortTitle: 'Unique IDs',
        tagline:
          'Why centralized sequences stall under partitions and how `(node, boot, seq)` stays totally available.',
        capBadge: 'TOTAL AVAILABILITY (AP)',
        maelstromRef: 'Lesson 02 · Autonomous IDs',
        theory: [
          'A centralized ID generator becomes a single point of failure the moment a network `partition` cuts nodes off from the coordinator.',
          'Partitioning the ID space per node — combining `(node_id, boot_epoch, local_seq)` like Snowflake or Relega’s `Worker { node, boot }` — guarantees global uniqueness with zero cross-node traffic.',
        ],
        experiment:
          'Click Split Network, then fire Generate ID multiple times. Watch both isolated islands mint globally unique IDs with zero collisions and zero inter-node coordination.',
        protocolJson: `// Client calls generate on any reachable node:
{
  "src": "c4",
  "dest": "n3",
  "body": { "type": "generate", "msg_id": 7 }
}
// Zero-coordination local reply:
{
  "src": "n3",
  "dest": "c4",
  "body": { "type": "generate_ok", "id": "n3-e1-007" }
}`,
        relegaCodeTitle: 'worker_id.rs',
        relegaCode: `// Each process launch receives a monotonic boot epoch
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct UniqueId {
    pub node: NodeId, // stable machine ID
    pub boot: u64,    // fresh incarnation on restart
    pub seq: u64,     // local monotonic actor sequence
}`,
        primaryAction: 'Generate IDs across random nodes',
      },
      {
        id: 'broadcast',
        num: '03',
        title: 'Broadcast, Gossip & Partition Healing',
        shortTitle: 'Broadcast',
        tagline:
          'Topology `gossip`, retry buffers, and anti-entropy healing once a `partition` clears.',
        capBadge: 'EVENTUAL CONSISTENCY',
        maelstromRef: 'Lesson 03 · Gossip & Healing',
        theory: [
          'Clients submit values via `broadcast` to any node; subsequent `read` calls on any node must eventually return the complete union of cluster messages.',
          'Under healthy links, forwarding unseen IDs tracked in `self.seen` avoids infinite storms. Under partitions, dropped frames require retry buffers and anti-entropy set reconciliation until neighbors acknowledge with `gossip_ok`.',
        ],
        experiment:
          '1) Click Split Network. 2) Broadcast on the left (`n0`) and right (`n3`) — watch both halves diverge. 3) Click Heal Partition and watch anti-entropy gossip converge all 5 nodes.',
        protocolJson: `{ "type": "broadcast", "message": 42 }

// Peer-to-peer gossip with acknowledgement:
{
  "from": "n0", "to": "n1",
  "type": "gossip", "values": [42, 77]
}
{ "from": "n1", "to": "n0", "type": "gossip_ok" }`,
        relegaCodeTitle: 'gossip_actor.rs',
        relegaCode: `// Idempotent gossip: duplicates ignored via seen
fn on_gossip(
    &mut self,
    from: NodeId,
    vals: &[u64],
) -> Vec<Action> {
    let fresh: Vec<u64> = vals
        .iter()
        .copied()
        .filter(|&v| self.seen.insert(v))
        .collect();
    if fresh.is_empty() {
        return vec![];
    }
    self.peers_except(from)
        .map(|p| {
            let msg = Msg::Gossip(fresh.clone());
            Action::Send(p, msg)
        })
        .collect()
}`,
        primaryAction: 'Broadcast to left node (n0)',
        secondaryAction: 'Broadcast to right node (n3)',
      },
      {
        id: 'g-counter',
        num: '04',
        title: 'Conflict-Free Counter (CRDT G-Counter)',
        shortTitle: 'G-Counter',
        tagline:
          'Why naive `read → +1 → write` loses increments during splits, while per-node CRDT vectors always converge.',
        capBadge: 'CRDT · STRONG EVENTUAL',
        maelstromRef: 'Lesson 04 · CRDT Vector',
        theory: [
          'A single shared counter updated via `read → +delta → write` loses updates whenever two partitioned nodes overwrite each other.',
          'A `CRDT G-Counter` stores one monotonic slot per node: `{ n0: 5, n1: 0, n2: 0, n3: 3, n4: 0 }`. Each node increments only its own slot, and `merge(a, b)` takes element-wise `max(a[i], b[i])` — commutative, associative, and idempotent across reordering or retries.',
        ],
        experiment:
          'Split the network, click `add(+5)` on `n0` and `add(+3)` on `n3`. Left reads `5`, right reads `3`. Heal the partition and watch every node converge cleanly to `8` with zero lost increments.',
        protocolJson: `// Per-node vectors before merge:
{ "n0": { "n0": 5, "n1": 0, "n2": 0, "n3": 0, "n4": 0 }, "sum": 5 }
{ "n3": { "n0": 0, "n1": 0, "n2": 0, "n3": 3, "n4": 0 }, "sum": 3 }

// After merge(a, b) = element-wise max:
{ "all": { "n0": 5, "n1": 0, "n2": 0, "n3": 3, "n4": 0 }, "sum": 8 }`,
        relegaCodeTitle: 'g_counter_crdt.rs',
        relegaCode: `// Pure CRDT G-Counter: resilient to reorder & duplicates
pub struct GCounter([u64; 5]);

impl GCounter {
    pub fn add(&mut self, idx: usize, delta: u64) {
        self.0[idx] += delta;
    }
    pub fn merge(&mut self, other: &Self) {
        for (a, &b) in self.0.iter_mut().zip(&other.0) {
            *a = (*a).max(b); // commutative & idempotent
        }
    }
    pub fn total(&self) -> u64 {
        self.0.iter().sum()
    }
}`,
        primaryAction: 'add(+5) on left node (n0)',
        secondaryAction: 'add(+3) on right node (n3)',
      },
      {
        id: 'kafka-log',
        num: '05',
        title: 'Replicated Log & Paxos Majority Quorum',
        shortTitle: 'Replicated Log',
        tagline:
          'Strictly monotonic `offsets`, majority quorums, and preventing split-brain log divergence.',
        capBadge: 'LINEARIZABLE (CP / PAXOS)',
        maelstromRef: 'Lesson 05 · Quorum Log',
        theory: [
          'An append-only event log (`send`, `poll`, `commit_offsets`) demands one agreed sequence of offsets. CRDT merges cannot reconcile two partitioned sides assigning `offset #4` to different payloads.',
          'Strong ordering requires majority quorum agreement (`> N/2` voters, `3 of 5` here) — exactly how `relega-cluster` Multi-Slot Paxos and `DiskReplicaStore` with `fsync` work. The 2-node minority must refuse writes so history never forks.',
        ],
        experiment:
          '1) Append two entries while connected (`offsets #0, #1`). 2) Split the network. 3) Appending on minority `n0` returns `NO QUORUM`. 4) Appending on majority `n3` commits `offset #2`. 5) Heal and watch lagging nodes catch up.',
        protocolJson: `// Client appends an entry to topic "orders":
{ "type": "send", "key": "orders", "msg": "pay#104" }

// Committed only after Paxos quorum (>= 3 of 5 voters):
{ "type": "send_ok", "offset": 2, "quorum": "3/5 fsync" }`,
        relegaCodeTitle: 'relega_paxos_log.rs',
        relegaCode: `// Real Sans-I/O simulator inside relega-cluster
let voters = [1, 2, 3, 4, 5];
let mut net = relega_cluster::sim::Network::for_entities(
    voters, 8, 2,
);
net.propose(0, leader, Command::enqueue(key, id, payload));
// Replicas wait for Event::Persisted (fsync) before Accepted.
// Minority islands (2/5) can never forge a quorum.`,
        primaryAction: 'Append on majority (n3)',
        secondaryAction: 'Append on minority (n0)',
      },
      {
        id: 'transactions',
        num: '06',
        title: 'Transactions, CAP Theorem & Isolation Levels',
        shortTitle: 'Transactions & CAP',
        tagline:
          '`Total Availability` (AP, weak isolation) vs `Strict Serializability` (CP / Relega Paxos).',
        capBadge: 'CAP TRADEOFF · AP vs CP',
        maelstromRef: 'Lesson 06 · CAP & Isolation',
        theory: [
          'The final lab confronts the CAP theorem head-on: during a network partition you cannot both accept writes on every node (`Total Availability`) and preserve `Strict Serializability`.',
          'Under `AP` mode, both halves commit conflicting writes `w(x=10)` and `w(x=20)`, producing `Lost Update` or `Write Skew` on heal. Financial ledgers like TigerBeetle and Relega’s Paxos cluster choose `CP`: the minority aborts cleanly (`NoQuorum`) so `Σ Debits = Σ Credits` never breaks.',
        ],
        experiment:
          'Toggle between `AP` and `CP`, split the network, and run conflicting writes on left (`x=10`) and right (`x=20`) — compare what happens after healing the partition.',
        protocolJson: `{
  "type": "txn",
  "ops": [ ["r", "x", null], ["w", "x", 10] ]
}
// AP: both halves commit -> conflict x=10 vs x=20!
// CP (Paxos): minority -> abort(NoQuorum), zero anomalies.`,
        relegaCodeTitle: 'cap_isolation.rs',
        relegaCode: `// Relega makes the consistency boundary explicit:
// - Local sessions: fast per-key FIFO actors in RAM
// - Financial ledger (TigerBeetle): Strict Serializability:
//   1) Commands ordered in one replicated Paxos log
//   2) Stale owners fenced by monotonic epochs
//   3) Σ Debits == Σ Credits holds across every crash`,
        primaryAction: 'Txn on left node: w(x = 10)',
        secondaryAction: 'Txn on right node: w(x = 20)',
      },
    ],
  },
};
