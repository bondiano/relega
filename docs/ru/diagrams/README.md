# Диаграммы процессов и архитектуры Relega

[Архитектура](../architecture.md) · [Формальные спецификации](../../../specs/tla/README.md) · [Кластер](../cluster.md) · [Хранилище](../storage.md)

В этом каталоге собраны два дополняющих друг друга набора проверенных диаграмм процессов:

1. **Формальные графы состояний и трассы TLA+ / TLC (`tla/`):** извлечены напрямую из дампов проверки моделей TLC (`tlc2.TLC -dump dot,actionlabels,colorize`) для [`specs/tla/RelegaConsensus.tla`](../../../specs/tla/RelegaConsensus.tla) и [`specs/tla/RelegaOwnershipHandoff.tla`](../../../specs/tla/RelegaOwnershipHandoff.tla) скриптом [`specs/tla/export_diagrams.py`](../../../specs/tla/export_diagrams.py). Каждое число узлов и каждое ребро перехода соответствует реально достижимым состояниям и действиям TLC. Полный набор TLC на более чем 105M состояний описан в [`specs/tla/README.md`](../../../specs/tla/README.md), включая [`RelegaReconfigCompaction.tla`](../../../specs/tla/RelegaReconfigCompaction.tla) для конфигураций Joint Consensus `3->3`, `3->5` и `5->3`.
2. **Диаграммы архитектуры и последовательностей процессов D2 (`d2/`):** сверенные с исходным кодом файлы `.d2`, отрендеренные в `.svg` и `.png`, которые покрывают каждый процесс рантайма, хранилища, консенсуса, передачи владения и каналов в Relega.

## 1. Формальные диаграммы процессов TLA+ / TLC (`tla/`)

| Диаграмма | Спецификация и конфигурация | Что показывает | Файлы |
| --- | --- | --- | --- |
| **Протокол консенсуса Paxos (фактор-граф TLC)** | [`RelegaConsensus.tla`](../../../specs/tla/RelegaConsensus.tla) (`RelegaConsensusViz.cfg`, 11,416 состояний / 61,384 перехода; полный TLC: 96.4M состояний, 0 ошибок) | Все достижимые фазы Paxos (`Prepare -> Promise Quorum -> Accept -> Accepted Quorum -> Decided -> All 3 Voters Committed`), запись на диск через `fsync` до ответа, циклы отказов `Crash`/`Restart` и все 5 доказанных инвариантов безопасности | [SVG](../../diagrams/tla/consensus-protocol-graph.svg) · [PNG](../../diagrams/tla/consensus-protocol-graph.png) · [DOT](../../diagrams/tla/consensus-protocol-graph.dot) |
| **Владение, передача и outbox внешней доставки (фактор-граф TLC)** | [`RelegaOwnershipHandoff.tla`](../../../specs/tla/RelegaOwnershipHandoff.tla) (`RelegaOwnershipHandoffViz.cfg`, 154 состояния / 439 переходов; полный TLC: 12,403 состояния, 0 ошибок) | Жизненный цикл единственного владельца, `Drain`/`Activate`/`AbortHandoff`, `Fail`, ограждение `Recover`, `StaleFinishFenced`, пред-отправочный `ClaimHeadEffect`, `DeliverResponseLost -> Outbox Unknown`, `ReconcileUnknownConfirmed` и все 7 доказанных инвариантов безопасности | [SVG](../../diagrams/tla/ownership-handoff-graph.svg) · [PNG](../../diagrams/tla/ownership-handoff-graph.png) · [DOT](../../diagrams/tla/ownership-handoff-graph.dot) |
| **Конкретная трасса сбоя и фенсинга TLC** | [`RelegaOwnershipHandoff.tla`](../../../specs/tla/RelegaOwnershipHandoff.tla) (точный путь состояний `S0..S11`) | Пошаговая достижимая трасса исполнения TLC: `Admit -> Claim -> Begin -> Drain -> Recover -> StaleFinishFenced -> Begin(e=2) -> Finish -> ClaimHeadEffect -> DeliverResponseLost(Unknown) -> ReconcileUnknownConfirmed` | [SVG](../../diagrams/tla/ownership-tlc-trace.svg) · [PNG](../../diagrams/tla/ownership-tlc-trace.png) · [DOT](../../diagrams/tla/ownership-tlc-trace.dot) |

### Повторная генерация TLA+ диаграмм из TLC

```sh
TLA2TOOLS_JAR=/path/to/tla2tools.jar python3 specs/tla/export_diagrams.py
```

Требуются Java + `tla2tools.jar` (или `tlc` в `PATH`) и Graphviz (`dot`).

## 2. Диаграммы процессов и архитектуры D2 (`d2/`)

| # | Процесс | Охват | Файлы |
| --- | --- | --- | --- |
| 01 | **Архитектура workspace и топология каналов** | Все слои (`relega-core`, `relega-tokio`, `relega-sqlite`, `relega-cluster`, `relega-cluster-net`, фасад Telegram, WebRooms, Discord, ESP32) со сверенными рёбрами из `xtask/src/graph.rs` | [SVG](../../diagrams/d2/01-architecture-layers.svg) · [PNG](../../diagrams/d2/01-architecture-layers.png) · [D2](../../diagrams/d2/01-architecture-layers.d2) |
| 02 | **Жизненный цикл актора, приём и супервизия** | FIFO-очередь по ключу, разрешения семафора, `Actor::receive`, `TelemetrySink`, перехват паник и карантин `RestartBudget`, `health()` и передача при остановке в `FailureLog` | [SVG](../../diagrams/d2/02-actor-lifecycle-supervision.svg) · [PNG](../../diagrams/d2/02-actor-lifecycle-supervision.png) · [D2](../../diagrams/d2/02-actor-lifecycle-supervision.d2) |
| 03 | **Надёжные ходы, outbox и потоки фактов** | Tx1 `admit` с дедупликацией и проверкой конфликтов, атомарная фиксация Tx2 `complete_turn`, пред-отправочный `claim_next_effect`, `Delivered` против `Unknown` (`BlockedByUnknown`), авторизованный `reconcile_unknown` и `poll_subscription` + `Gap` | [SVG](../../diagrams/d2/03-durable-turn-outbox-streams.svg) · [PNG](../../diagrams/d2/03-durable-turn-outbox-streams.png) · [D2](../../diagrams/d2/03-durable-turn-outbox-streams.d2) |
| 04 | **Многослотовый Paxos и реальный `fsync` на диск** | RPC от `ClusterNode` к 3 голосующим по TCP+mTLS, атомарный `fsync + rename` в `DiskReplicaStore` до ответов `Promise`/`Accepted`/`Learn` и догоняющая синхронизация `BackgroundBarrier` для отстающего узла | [SVG](../../diagrams/d2/04-paxos-consensus-disk.svg) · [PNG](../../diagrams/d2/04-paxos-consensus-disk.png) · [D2](../../diagrams/d2/04-paxos-consensus-disk.d2) |
| 05 | **Живая передача владения, фенсинг эпох и внешняя доставка** | `Drain` / `Activate` / `Abort` / `Recover`, фенсинг `Rejected(Stale)` на старой эпохе, пред-отправочная запись `DiskClaimLog`, доставка `DeliveryId(key, seq, idx)`, `Ack` против `Unknown` | [SVG](../../diagrams/d2/05-handoff-fencing-delivery.svg) · [PNG](../../diagrams/d2/05-handoff-fencing-delivery.png) · [D2](../../diagrams/d2/05-handoff-fencing-delivery.d2) |
| 06 | **Аутентифицированные WebRooms и восстановление** | `POST /auth/login` (`HttpOnly`), воспроизведение `last_cursor` по WS `v = 2` до живого потока, изоляция акторов комнаты и личных акторов, `Close 4008` для медленного потребителя, отзыв доступа `Close 4003` и авторизованный `GET /rooms/{id}/events` | [SVG](../../diagrams/d2/06-webrooms-recovery-flow.svg) · [PNG](../../diagrams/d2/06-webrooms-recovery-flow.png) · [D2](../../diagrams/d2/06-webrooms-recovery-flow.d2) |
| 07 | **Автономный адаптер Discord** | `twilight-gateway` -> `events.rs`/`key.rs` (`GuildMember`/`DirectMessage`/`SharedChannel`, `ReplyTarget`) -> `Profile::step` -> outbox `SqliteDurableHost` -> `twilight-http` (`Delivered` против `Unknown`) | [SVG](../../diagrams/d2/07-discord-adapter-flow.svg) · [PNG](../../diagrams/d2/07-discord-adapter-flow.png) · [D2](../../diagrams/d2/07-discord-adapter-flow.d2) |
| 08 | **Конвейер диспетчеризации обновлений и роутера** | `early_filter` -> `WaitSlot` (`telegram_wait_bypass`) -> `Router` в порядке объявления -> `.authorize()` (`Grant<T>` против терминального `Deny`) -> `FlowRegistry` -> `Change` | [SVG](../../diagrams/d2/08-update-dispatch-router.svg) · [PNG](../../diagrams/d2/08-update-dispatch-router.png) · [D2](../../diagrams/d2/08-update-dispatch-router.d2) |
| 09 | **Middleware клиента, приоритетная очередь и повторы** | `Execute<R>` -> `ClientDefaults` -> трансформеры `Transformer` -> приоритетные полосы `RequestQueue` -> `reqwest`/`ureq` -> `Outcome::{Transient, Permanent, Unknown}` и надёжный outbox | [SVG](../../diagrams/d2/09-client-transport-retry.svg) · [PNG](../../diagrams/d2/09-client-transport-retry.png) · [D2](../../diagrams/d2/09-client-transport-retry.d2) |
| 10 | **Нативный стриминг черновиков Bot API 10.5** | `stream_draft` (`sendMessageDraft` каждые 250 мс) с отменой через `DraftRegistry` до почтового ящика при `stopped_message_generation`, исключающей взаимную блокировку очереди | [SVG](../../diagrams/d2/10-draft-streaming.svg) · [PNG](../../diagrams/d2/10-draft-streaming.png) · [D2](../../diagrams/d2/10-draft-streaming.d2) |
| 11 | **Рендер живых диалогов и защита `@rev`** | `FlowRegistryPlugin` -> `FlowStore` -> проверка устаревшего `@rev` с тостом -> `Nav<Step, Sub>` действия/виджета -> асинхронный `load:` -> чистый `view:` -> `EditLive`/замена медиа -> `@rev+1` | [SVG](../../diagrams/d2/11-multistep-dialogs.svg) · [PNG](../../diagrams/d2/11-multistep-dialogs.png) · [D2](../../diagrams/d2/11-multistep-dialogs.d2) |
| 12 | **Жизненный цикл персистентных флоу и двойные дедлайны** | `FlowPlugin` -> `FlowEngine` -> версионированный `KvFlowStore` + двойные дедлайны (`ttl` + таймаут ожидания) -> `StepDecision` -> `DurableFlowDriver` + `OperationLedger` | [SVG](../../diagrams/d2/12-flow-lifecycle.svg) · [PNG](../../diagrams/d2/12-flow-lifecycle.png) · [D2](../../diagrams/d2/12-flow-lifecycle.d2) |
| 13 | **Четыре времени жизни и граница `Grant<T>`** | `Provides<T>` (`Res<T>`), `State<S>`, `TurnScope` и `!Sync !Clone Grant<T>`, которому компилятор не даёт утечь в `Sync`-состояние сессии | [SVG](../../diagrams/d2/13-di-lifetimes-grants.svg) · [PNG](../../diagrams/d2/13-di-lifetimes-grants.png) · [D2](../../diagrams/d2/13-di-lifetimes-grants.d2) |
| 14 | **Области хранения и двухфазная компакция** | Личный `VersionedSessionStore`, CAS в `SharedStore`, `DurableHost` (`Tx1`/`Tx2`) и event sourcing: подготовка со снимком CRC32 -> атомарное продвижение -> пакетная обрезка хвоста | [SVG](../../diagrams/d2/14-storage-ownership-compaction.svg) · [PNG](../../diagrams/d2/14-storage-ownership-compaction.png) · [D2](../../diagrams/d2/14-storage-ownership-compaction.d2) |
| 15 | **Многоуровневая пирамида тестирования** | Юнит/агрегаты -> оффлайн `conversation()`/`DialogDriver` -> `tokio rig` и loopback HTTP -> падения ОС `abort()` на SQLite -> Docker PG17/Redis/Valkey -> DST/BFS/TLC | [SVG](../../diagrams/d2/15-testing-tiers.svg) · [PNG](../../diagrams/d2/15-testing-tiers.png) · [D2](../../diagrams/d2/15-testing-tiers.d2) |
| 16 | **Защита края вебхука и `AckBoundary`** | Telegram HTTPS -> обратный прокси TLS -> `relega-axum` (`401` без чтения тела, фильтр CIDR, лимит `413`, `/healthz`) -> `AckBoundary::InMemory` против `AckBoundary::Logged` | [SVG](../../diagrams/d2/16-webhook-operations.svg) · [PNG](../../diagrams/d2/16-webhook-operations.png) · [D2](../../diagrams/d2/16-webhook-operations.d2) |
| 17 | **Роли владения ESP32, `FlashStore` и MQTT 5** | `Standalone` / `Edge` / `Remote` -> двухслотовый `FlashStore` с CRC32 -> канонический CBOR (`RLCB`) -> Sans-I/O MQTT 5 (`PUBACK` на брокере против `WireFrame::Ack` фиксации в приложении) | [SVG](../../diagrams/d2/17-esp32-roles-flash.svg) · [PNG](../../diagrams/d2/17-esp32-roles-flash.png) · [D2](../../diagrams/d2/17-esp32-roles-flash.d2) |

### Повторная генерация диаграмм D2

```sh
# Validate all D2 sources
for f in docs/diagrams/d2/*.d2; do d2 validate "$f"; done

# Render with the D2 CLI
d2 --theme=1 --layout=elk   docs/diagrams/d2/01-architecture-layers.d2 docs/diagrams/d2/01-architecture-layers.svg
d2 --theme=1 --layout=dagre docs/diagrams/d2/02-actor-lifecycle-supervision.d2 docs/diagrams/d2/02-actor-lifecycle-supervision.svg
```
