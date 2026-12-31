# План: продакшн-укрепление распределённого стека Relega, масштабирование и глубокая верификация (без релиза)

> **Статус:** черновик плана для дальнейшей проработки и запуска через `/goal` (без бампа версий, публикации крейтов и релизных артефактов).  
> **Базовая точка:** `HEAD 4d8432f` (`0.4.0`), результаты аудита `relega-cluster`, `relega-cluster-net`, `relega-cluster-store`, `specs/tla/`, `deploy/` и [отчёта верификации v0.4.0](v040-verification-report.md).  
> **Область работ:** устранение всех подтверждённых P0/P1-багов корректности и durability, честная 5-уровневая верификация без ослабленных оракулов и тестового «театра», реальное горизонтальное масштабирование `ClusterDurableHost` (`OpaqueLog` + `redb` + `NodeGroupWal`), Day-2 эксплуатация и паритет с Restate / OpenRaft / TigerBeetle в части консенсуса, обсервабилити и Kubernetes.

---

## 0. Ненарушаемые инварианты репозитория (проверка на каждой фазе)

1. **Ноль `unsafe`:** `#![forbid(unsafe_code)]` во всех крейтах воркспейса.
2. **Изоляция `relega-cluster`:** `#![no_std]` + `alloc`, ровно `0` normal/dev/build-зависимостей, обязательная кросс-компиляция под ESP32 (`riscv32imc-unknown-none-elf`, `riscv32imac-unknown-none-elf`).
3. **Запрет поведенческого `cfg(test)` (`cargo relega style`):** все fault-инъекции, транспорт, файловая система, часы, `StorageBackend` и архив снэпшотов инжектируются через DI-трейты — никогда через `#[cfg(test)]` / `cfg!(test)` в библиотечном коде. Соблюдаются `unwrap_used = "warn"`, `missing_docs = "warn"`, `absolute_paths = "warn"`, `unused_must_use = "deny"`.
4. **Границы графа зависимостей (`cargo relega graph` и `cargo deny check`):**
   - `Build::ClusterNet` не тянет `redb`, `relega-storage`, `reqwest`, `hyper`, `axum`, `rusqlite`, `opentelemetry`.
   - `Build::ClusterStore` изолирует `redb` и не тянет `reqwest`, `hyper`, `axum`, `rusqlite`, `opentelemetry`.
   - Для метрик использовать уже присутствующий в воркспейсе `metrics` (`0.25`) + `tracing` (`0.1`).
   - Адаптеры объектного хранилища (S3/HTTP) выносить в отдельный крейт (либо за изолированную фичу вне дефолтного графа `Build::ClusterStore`), оставляя чистый трейт в `relega-cluster-store`.
   - Новые зависимости обязаны соответствовать [deny.toml](../../deny.toml) и MSRV `1.94`.
5. **Только честные доказательства:** никаких `AsyncMutex` поверх конкурентных чекеров, никаких no-op `iptables`-правил, никаких бенчмарков `Admit`, выдаваемых за `redb`-нагрузку, и никакого ослабления инвариантов ради зелёного CI.
6. **Без релиза:** версии крейтов (`0.4.0`), `CHANGELOG.md`, `scripts/publish.sh` и теги в рамках этого плана **не** трогаются.

---

## Фаза 0 — Красный регрессионный сьют (P0/P1) и честный базовый замер

**Цель:** до первого изменения библиотечного кода зафиксировать падающими регрессионными тестами каждый подтверждённый баг v0.4.0 и снять честный baseline для `ClusterDurableHost` (`OpaqueLog` + `redb` + `NodeGroupWal`), так как в текущем `bench_1..3` `redb` фактически не вызывается.

### 0.1 Красный регрессионный сьют (должен падать на `4d8432f` и стать зелёным в Фазах 1–3)

- **`crates/cluster/tests/p0_v05_consensus_regressions.rs`:**
  1. `install_snapshot_must_preserve_future_accepted_window_votes` — отставший вотер принял `Accept(slot=6)` в `accepted_window`, получил `InstallSnapshot(base_slot=5)`, перезапустился через `DiskReplicaStore::replace_snapshot` → проверка, что голос за `slot=6` не утерян и второй кворум не может закоммитить другое значение.
  2. `leader_lease_must_not_serve_stale_read_when_quorum_commits_new_leader` — синхронные часы (0 skew, 0 pause), изоляция лидера, коммит на `{2,3}`, `ReadIndex` на изолированном лидере в пределах `lease_ticks` не смеет вернуть устаревший слот.
  3. `cold_reads_must_not_complete_on_preexisting_local_commit` — задержанный локальный `Accepted`/`Persist(Commit(1))` после потери `steady_ballot` и коммита `slot=2` на `{2,3}` не смеет выдать `ReadReady(at_slot=1)` для нового `cold_read`.
  4. `pipelined_phase1_adoption_must_not_commit_post_reconfig_slot_under_old_config` — `adopted = {2: ReconfigureJoint([4,5,6]), 3: OpB}` не смеет закоммитить слот `3` кворумом `{1,2}` без `[4,5,6]`.
  5. `timeout_on_rejected_slot_must_not_retry_already_decided_pipeline_siblings` — таймаут слота `s` не эмитит `Action::Retry` для слота `s+1`, уже лежащего в `decided_buffer`.
  6. `invalid_reconfigure_joint_must_not_brick_wal_and_zero_proposal_id_must_not_loop` — пустой/дублированный `ReconfigureJoint` отвергается до WAL; `ProposeWithId(ProposalId::ZERO)` не уходит в бесконечный цикл; `Ballot { counter: u64::MAX }` не паникует.
  7. `read_heartbeat_stale_ballot_must_reject_and_transfer_leadership_must_not_leak_reads` — `ReadHeartbeat` с `ballot < promised` возвращает `Reject` и снимает `steady_ballot`; `TransferLeadership` переводит `pending_reads` в `cold_reads` без утечки.
  8. `chat_prune_receipts_replay_dlq_claim_intent_and_ack_epoch_safety` — `PruneReceipts` сохраняет receipts для `dead_letters`; `ReplayDeadLetter` обновляет `receipt.seq`; повторный `ClaimIntent` тем же owner не отравляет intent в `Unknown`; `Ack` проверяет `owner_epoch == owner.epoch`.

- **`crates/cluster-net/tests/p0_v05_net_disk_regressions.rs`:**
  1. `node_group_wal_must_compact_and_replay_on_runtime_reattach_and_reconfig` — multi-shard реконфигурация + рестарт не даёт `DiskError::ConfigMismatch`; `remove_shard_runtime` + `add_shard_runtime` не теряет дельты из `NodeGroupWal`; размер `NodeGroupWal` ограничен после компакции шардов.
  2. `cleanup_orphan_temps_must_not_delete_active_temp_of_live_process` — параллельный `open` в той же `data_dir` не удаляет `.tmp.<my_pid>.*` активной компакции.
  3. `swim_gossip_enqueue_must_not_wipe_suspicion_and_prevent_dead_promotion` — зависший/неотвечающий пир с непустой очередью `control_tx` обязан перейти `Alive -> Suspect -> Dead` за `swim_suspicion_timeout`.
  4. `swim_remote_reconnect_must_not_bump_peer_incarnation_and_reject_draining` — после циклов подозрений/DNS-обновлений нода всё ещё может распространить `PeerState::Draining` по кластеру.
  5. `snapshot_chunk_rpc_must_route_to_bulk_lane_not_control_lane` — `WireFrame::is_control_priority()` возвращает `false` для `FetchSnapshotChunk` и `SnapshotChunk`.
  6. `graceful_drain_must_handoff_owned_chats_on_worker_role` — `NodeRole::Worker` при `graceful_drain` реально передаёт все принадлежащие ему ключи.
  7. `delivery_reconcile_unknown_must_not_swallow_stale_owner_and_automigrate_must_release_reservation_on_lease_err` — `ReconcileIntent` не стирает локальный `Unknown` при `Rejected(Stale)`; сбой `acquire_lease` освобождает `HandoffReservation`.

- **`crates/cluster-store/tests/p0_v05_store_split_saga_regressions.rs`:**
  1. `paxos_install_snapshot_must_sync_redb_and_never_skip_compacted_slots` — 3 вотера + `RedbShardStore`, изоляция фолловера 3, запись + компакция на `{1,2}`, хил фолловера 3 → `redb` на фолловере 3 содержит 100% ключей, а не пропускает `(already_applied, base_slot]`.
  2. `redb_apply_batch_commit_error_must_halt_and_apply_op_error_must_rollback_wtx` — ошибка `commit()` (crash-FS `ENOSPC`) останавливает реплику (`Halted`), а битый `ImportRangeChunk` не коммитит пустые 14 таблиц.
  3. `dirty_flag_timer_must_clear_and_worker_pool_must_not_starve_past_limit` — после отмены/выполнения таймеров на `> limit` акторах `DIRTY_KEYS_TABLE` очищается, новые акторы обслуживаются без голодания.
  4. `fast_peek_idempotent_effect_and_subscription_crash_lease_and_domain_ops_age_pruning` — `fast_peek` + `mark_effect_delivered` работает; `SIGKILL`/обрыв воркера подписки возвращает позиции по истечении lease; `prune_retention` удаляет старые `domain_ops`, а не лексикографически первые свежие.
  5. `split_crash_recovery_must_not_freeze_parent_or_double_fire_schedules` — крэш после `BeginSplit` и после `SetShardFence` восстанавливается (abort или resume); ключи parent `[lo, split_key)` остаются доступны на время копирования; `admit_due_msg5` не запускает таймер дважды на parent и child.
  6. `saga_concurrent_transfers_timeout_compensation_crash_and_self_transfer` — 8 конкурентных переводов на один счёт без `SequenceMismatch`; срабатывание `SAGA_TIMEOUT_HANDLER` корректно компенсирует зависший холд; крэш между `VoidHold` и `persist_envelope("compensated")` не создаёт деньги; `from == to` сохраняет баланс инвариантным.

### 0.2 Честный базовый замер `ClusterDurableHost` (`OpaqueLog` + `redb`)
- Добавить в `crates/cluster-store/tests/cluster_store_bench.rs` отдельный сценарий `bench_0_durable_host_redb_baseline` (реальные вызовы `ClusterDurableHost::admit` + `complete_turn_guarded` + `load_actor` через `Command::OpaqueLog` + `RedbShardStore` + live mTLS 1.3 + реальный `fsync`) для `3` и `5` вотеров × `1 / 16 / 64` шардов при двух режимах нагрузки: фиксированные 32 воркера и масштабируемые `min(16 * shards, 256)` воркеров.
- Сохранить замер в `docs/plans/v050-baseline-evidence.md` до начала оптимизаций Фазы 4.

### Ворота Фазы 0
- Все регрессионные тесты скомпилированы, воспроизводят заявленные баги на `4d8432f` (подтверждённый RED).
- Базовые цифры `OpaqueLog + redb` зафиксированы.

---

## Фаза 1 — Исправление P0/P1 в консенсусном ядре (`crates/cluster`)

**Цель:** устранить все нарушения Agreement, Linearizability, Joint Consensus и liveness в `#![no_std]`-ядре при сохранении 0 зависимостей и ESP32-сборки.

### 1.1 Безопасность `InstallSnapshot`, `ReadIndex`, `LeaderLease` и Joint Consensus (`replica.rs`, `protocol.rs`, `codec.rs`)
- **`accepted_window` в `InstallSnapshot` (`replica.rs:1488-1492`):**
  - В `install_snapshot` сохранять `self.disk.accepted_window` для всех слотов `slot > snapshot.base_slot` прямо внутри `Durable` перед `WalDelta::ReplaceImage(state)` (и отбрасывать только `slot <= snapshot.base_slot`).
  - В `DiskReplicaStore::replace_snapshot` гарантировать, что `accepted_window` из `state` сериализуется в `.snap` полностью и восстанавливается при `open()`.
- **Исправление `cold_reads` (`replica.rs:698-704, 1553-1557`):**
  - Хранить для каждого `cold_read` минимальный барьерный слот/баллот (`ColdRead { read_id, issued_after_slot, required_ballot: Option<Ballot> }`, либо связывать с конкретным `barrier_proposal_id` барьера, стартовавшего *после* прихода `Event::ReadIndex`).
  - Освобождать `cold_read` строго после коммита нового лидерского слота/барьера, начатого **после** регистрации этого `read_id`, а не любого исторического `learned_from.is_none()`.
- **Исправление `LeaderLease` (`replica.rs:647-664, 716-721, 1027, 1150, 1285-1330`):**
  - Добавить follower-side election holdoff (`follower_lease_until_tick` + `follower_lease_leader: Option<NodeId>`): фолловер обновляет holdoff при приёме `Accept`/`ReadHeartbeat` от текущего лидера и отклоняет `Prepare` от других кандидатов до истечения `follower_lease_until_tick` (с учётом max clock drift bound).
  - Привязывать `leader_lease_until_tick` к моменту **отправки** `Accept`/`ReadHeartbeat` (`sent_tick`), а не к моменту получения ACK, с консервативным запасом под clock drift (`lease_ticks` строго `< follower_holdoff / (1 + 2 * max_drift)`).
  - Сделать `Event::Tick` строго монотонным по `Instant`/логическим тикам (документировать контракт + сбрасывать lease при обнаружении аномального скачка шага `delta > lease_ticks`).
  - *(Альтернатива на обсуждение перед `/goal`: по умолчанию отключить `LeaderLease` до внедрения `PreVote` в Фазе 5 и оставить строгий кворумный `ReadIndex` как единственный линейризуемый режим).*
- **Pipeline barrier на `ReconfigureJoint` в `finish_prepare_quorum` (`replica.rs:1182-1237`):**
  - При восстановлении окна в Phase 1b: если среди `adopted` слотов встречается `is_reconfiguration()` на слоте `r`, рассылать `Accept` **только** для слотов `<= r`, не вставлять слоты `> r` в `rounds` и очищать `steady_ballot = None`. Слоты `> r` восстанавливаются новым раундом уже после применения `r` и смены `VoterConfig`.
  - В `apply()` при `cfg_changed` очищать оставшиеся `self.rounds` (переводя локальные в `displaced_local` / `Retry`), чтобы ни один слот не продолжал собирать кворум по старому конфигу.

### 1.2 Протокольная гигиена, `LogReplica` и state machine (`replica.rs`, `log_replica.rs`, `chat.rs`, `probes.rs`)
- **`timeout()` (`replica.rs:845-875`):** не эмитить `Action::Retry` для соседних слотов в `self.rounds`, которые уже есть в `decided_buffer`, в `pending`, или успели разослать `Accept` — переводить их в `displaced_local` (сохраняя `ProposalId` для точной дедупликации при долёте `Learn`).
- **`Action::SnapshotInstalled` + `LogReplica`:**
  - Добавить `Action::SnapshotInstalled { base_slot: u64, from: NodeId, config_version: u64 }` в `protocol.rs`, чтобы внешний движок (`cluster-net` / `RedbShardStore`) получал явный сигнал о скачке `base_slot` и синхронизировал `redb` до разблокировки `apply_batch` / `ReadIndex`.
  - Не ре-пропозить `displaced_local` с `ProposalId`, чей исход уже вошёл в установленный снэпшот: возвращать `Action::OutcomeUnknown(ProposalId)` (или трекать последние `K` committed `ProposalId` в `PartitionSnapshot`), исключая дублирование неидемпотентных `OpaqueLog`.
- **`ReadHeartbeat` и `TransferLeadership`:**
  - Отвечать `Message::Reject { slot: commit_slot, higher: promised }` на `ReadHeartbeat`, если `disk.promised > Some(ballot)` (снимает вечное зависание stale leader).
  - Добавить таймер ретрая/таймаута для `pending_reads` (очистка по истечении дедлайна).
  - В `TransferLeadership` вызывать `clear_steady_leadership()` (перевод `pending_reads -> cold_reads`, без утечки), проверять что `target` догнал `last_slot()` (иначе сначала слать `LearnRange`/`InstallSnapshot`), верифицировать `from` как члена текущего `VoterConfig`, и отдавать `Action::LeadershipTransferred` / статус-ответ.
- **Валидация и защита от DoS:**
  - Проверять `Command::ReconfigureJoint` в `is_valid_proposal()` теми же правилами, что в `decode_voter_list` (непустой, уникальные `NodeId != 0`, `<= MAX_VOTERS`).
  - В `Event::ProposeWithId` валидировать `proposal_id != ProposalId::ZERO`, `proposal_id.worker == self.worker` и синхронизировать `self.proposal_seq = self.proposal_seq.max(proposal_id.seq)`.
  - Защитить `ballot` от `u64::MAX` (отклонять `counter >= u64::MAX - 1` в `vote_prepare`/`Reject` вместо паники `.expect("ballot exhausted")`).
- **Исправления `chat.rs` и `probes.rs`:**
  - `prune_receipts` защищает `update_id` из `chat.dead_letters`; `ReplayDeadLetter` обновляет `receipts[id].seq`; добавить `Command::PurgeDeadLetters` и лимит на `dead_letters` + GC пустых неактивных `chats`.
  - `ClaimIntent`: повторный вызов от того же `owner_epoch` идемпотентен (инкрементирует `attempts` только на реальный retry после `ReleaseIntentClaim`, не отравляя в `Unknown`); `Ack` проверяет `owner_epoch == owner.epoch`; `ReconcileIntent` поддерживает терминальный `AbandonFailed` + сохраняет audit-след (`operator`, `reason`).
  - `AutoDeadLetter`: отдельный `Outcome::DeadLettered`, корректная обработка `max_attempts == 0`.
  - `AtomicBatch`: вместо `self.clone()` всей `Machine` использовать copy-on-write по затронутым ключам (`BTreeMap<ChatKey, Chat>` + delta receipts) — O(размер батча) вместо O(размер шарда).
  - Ограничить `probes.candidates`/`pings`/`waiting`/`displaced_local`/`pending_reads`/`cold_reads` явными лимитами в `ReplicaConfig` (включая `Command::Recover`).

### Ворота Фазы 1
- Все тесты `p0_v05_consensus_regressions` зелёные.
- `cargo test --locked -p relega-cluster`, `cargo relega style`, `cargo relega graph`, ESP32 `--release` сборки (`riscv32imc`, `riscv32imac`) зелёные.

---

## Фаза 2 — Dual-Store (`NodeGroupWal` + `redb`), `ClusterDurableHost`, Online Split/Merge и Sagas

**Цель:** устранить все сценарии потери данных, рассинхронизации `redb`, голодания воркеров, зависания сплитов и нарушения балансов в сагах.

### 2.1 Синхронизация Paxos ↔ `RedbShardStore` и fail-loud `apply_batch` (`node.rs`, `opaque.rs`, `redb_engine.rs`)
- **Fail-loud `OpaqueStateEngine::apply_batch`:** изменить сигнатуру `apply_batch` на `Result<Vec<Vec<u8>>, OpaqueApplyError>` (различая `SlotGap { expected, got }` и `Storage(String)`).
  - В `RedbShardStore::apply_batch`: проверять `slot == already_applied + 1` (пропуск только если `slot <= already_applied`; если `slot > already_applied + 1` — возвращать `Err(OpaqueApplyError::SlotGap)`).
  - При **любой** ошибке `apply_op` (включая `ImportRangeChunk`, `CompleteTurnGuarded`, `AdmitDueMsg5`) **откатывать `wtx`** (не вызывать `wtx.commit()`), либо применять операцию с атомарным savepoint/валидацией до мутации; для `ImportRangeChunk` собирать и валидировать поток (включая CRC32) до очистки целевых таблиц.
  - При `Err(OpaqueApplyError::Storage(_))` в `node.rs` немедленно переводить `Replica` в `Event::StorageFailed` (`Halted`) — никакого тихого пропуска слотов.
- **Автоматическая синхронизация `redb` при `InstallSnapshot` и рестарте:**
  - При получении `Action::SnapshotInstalled { base_slot, from, .. }` (или при обнаружении `SlotGap` / `base_slot > engine.applied_slot(shard)` на `bootstrap_shards` / `add_shard_runtime`) `run_voter_shard` ставит шард в состояние `SyncingOpaqueSnapshot` (приостанавливая `apply_batch` и `QueryOpaque`), автоматически запускает `install_opaque_snapshot_from_peer(from, shard, ...)` по `bulk_tx`, верифицирует `installed_slot >= base_slot`, реплеит хвост Paxos-лога `(installed_slot + 1)..=last_slot`, и только затем возобновляет обслуживание.
  - В `RedbShardStore::query(shard, at_slot, req)` проверять `applied_slot >= at_slot`; при отставании возвращать `Err(OpaqueQueryError::Behind { applied, required: at_slot })`, а в `node.rs` дожидаться `applied_slot >= at_slot` перед ответом на `ReadIndex`.
- **Безопасность стриминга снэпшотов `redb` (`redb_engine.rs`):**
  - Добавить CRC32-контрольную сумму заголовка и каждого чанка + строгий верхний лимит длины поля в `read_bytes` (защита от OOM-паники на битом потоке).
  - Включить `SPLIT_STAGING_TABLE` в `stream_mvcc_to_file` и `load_mvcc_from_file`; запретить `load_mvcc_from_file` откатывать `META_APPLIED_SLOT_KEY` назад (`if existing > final_slot`).
  - Добавить TTL и очистку `ExportSession`/`InstallSession` при обрыве/таймауте + очистку `.snap_staging` при `RedbShardStore::open`.

### 2.2 Ротация `NodeGroupWal`, персистентный каталог шардов и безопасность `disk.rs`
- **Сегментированный `NodeGroupWal`:** перейти от одного вечно растущего `node_{id}_group.wal` к сегментам `group_wal_{seg_id:08}.wal` (порог ротации, например 32–64 MiB). Хранить в метаданных сегмента `max_slot_per_shard: BTreeMap<usize, u64>`. Как только все шарды продвинули `.snap` `base_slot >= segment.max_slot[shard]`, старый сегмент безопасно удаляется + `sync_dir`.
- **Потоковый реплей `NodeGroupWal`:** заменить `fs::read(&path)` на потоковый `BufReader` (исключить OOM на старте).
- **Реплей при `add_shard_runtime` и порядок `bootstrap_shards`:**
  - Хранить `Arc<NodeGroupWal>` в `NodeInner`; при `add_shard_runtime` реплеить актуальные сегменты для данного `shard_id`.
  - В `bootstrap_shards` проверять `ConfigMismatch` *после* применения дельт из `NodeGroupWal`, а не до.
  - Не открывать неиспользуемый per-shard `.wal` FD, когда активен `NodeGroupWal` (снимает утечку 256 idle FDs).
  - Сохранять динамически смонтированные/сплитнутые шарды в атомарный локальный каталог `shards_catalog.bin` (tmp + fsync + rename + sync_dir), чтобы рестарт узла автоматически поднимал все child-шарды.
- **Чистый shutdown и изоляция `.tmp.`:**
  - В `DiskWriterPool::shutdown()` явно закрывать каналы (`Option<Sender>` drop) и вызывать `handle.join()` на всех OS-потоках, дожидаясь полной остановки в `ClusterNode::shutdown()`.
  - В `cleanup_orphan_temps` проверять PID из `.tmp.<pid>.<seq>`: никогда не удалять файлы с `pid == process::id()` или с живым PID.
  - Исправить `DiskClaimLog::save()` (не переигрывать старый `claims.wal` поверх более нового `claims.snap` — ввести монотонный `generation` в заголовок `claims.snap` и `claims.wal`).

### 2.3 Исправления `ClusterDurableHost` и `ClusterWorkerPool` (`host.rs`, `redb_apply.rs`)
- **`DIRTY_KEYS_TABLE` и `ClusterWorkerPool`:**
  - Сбрасывать `DIRTY_FLAG_TIMER` (через `refresh_dirty_timer_flag` по реальному наличию активных таймеров у `target_address`) во всех операциях: `CancelSchedule`, `ClaimDueS4`, `AdmitDueMsg5`, `PruneInactiveSchedules`, `PruneRetention`.
  - Добавить курсорную пагинацию `ListDirtyKeys { after_key: Option<String>, limit: usize }` и выполнять HRW-фильтрацию по страницам с round-robin по шардам; не прерывать весь цикл `poll_once` на ошибке одного актора (`StaleOwner` / `BlockedByUnknown`).
- **Outbox, Subscriptions, Retention и Cross-shard инварианты:**
  - Починить `fast_peek_idempotent_effect`: либо добавить отдельный `MarkIdempotentEffectDelivered` (проверяющий `idempotent == true` + `status == Pending | Claimed`), либо убрать ложный контракт и явно документировать 1-RTT fast-path.
  - В `MarkEffectUnknown` и `MarkEffectRetryOrFail` строго требовать `rec.status == EffectStatus::Claimed && rec.claim_epoch == owner_epoch` (нельзя откатить уже `Delivered`).
  - Для `idempotent == true` в `apply_claim_next_effect` добавить `claim_lease_ms` — повторный клейм разрешён только после истечения lease (не сжигать `max_attempts` конкурентными воркерами).
  - В `apply_poll_subscription` ввести `visibility_timeout_ms` (`delivered: BTreeMap<u64, u64>` — `pos -> lease_until_ms`), автоматический reclaim истекших позиций и валидацию `AckSubscription` (`position <= latest_pos` и `delivered.contains_key(&position)`).
  - В `DOMAIN_OPS_TABLE` добавить вторичный индекс `(created_at_ms, op_key)` (или `(slot, op_key)`) — `PruneDomainOperations` и `prune_retention` удаляют строго самые старые записи, а не лексикографически первые.
  - В `apply_prune_stream` уважать `policy.prune_batch_size` (ограниченные транзакции вместо одного огромного `wtx`).
  - В `CompleteTurnGuarded` валидировать, что `fact.stream_id` и `ScheduleOp::target_address` принадлежат текущему шарду (или возвращать явную ошибку маршрутизации).
  - Исправить `prune_expired_receipts_wtx` для отрицательных `i64` source IDs (`i64::MIN` по умолчанию вместо `0`).

### 2.4 Crash-Resumable Online Split/Merge (`split.rs`, `metadata.rs`, `host.rs`)
- **Убрать требование in-process `ManagedVoterHandle`:** перевести управление жизненным циклом шарда (mount/unmount/export/import/fence/prune) на аутентифицированные RPC-команды `ClusterNode`, чтобы `OnlineShardManager` работал поверх реального многохостового кластера.
- **Истинная двухфазная отказоустойчивость без простоя parent-ключей:**
  - Не поднимать `parent.epoch` выше версии в Shard 0 *до* копирования: оставить `parent` обслуживать `[lo, hi)` на `epoch = 2` во время **одного** потокового MVCC-копирования (убрать бесполезную двойную полную перезапись) + догона дельт (catch-up до `cutover_slot`), затем краткая атомарная отсечка: fence `[split_key, hi)` на parent → активировать child → `CommitSplit` в Shard 0 → асинхронный `PruneKeyRange` на parent.
  - Реализовать idempotent **reconciler / crash recovery** для `ShardState::Splitting` и `ShardState::Merging`: при рестарте координатора автоматически доводить незавершённый сплит/мердж до конца или безопасно откатывать через `abort_split`/`abort_merge` с очисткой осиротевших `shard_{id}.redb`/`.snap`/`.wal` файлов.
  - Монотонный `child_epoch` (не сбрасывать на `ShardEpoch(1)` при переиспользовании ID; выдавать глобально монотонный `next_shard_id` и `epoch`).
  - Убрать буферизацию всего диапазона в `Vec<u8>` (потоковый range-iterator `table.range(lo..hi)` напрямую в чанки) и прекратить клонировать всю `DOMAIN_OPS_TABLE` в каждый child (привязать `domain_ops` к `address`-префиксу, чтобы сплит и прунинг делили их чисто).
  - Уникальный `transfer_id` из Metadata Shard 0 + проверка непрерывности чанков `0..total` + epoch-fencing на `ImportRangeChunk`.
- **Epoch-fencing для multi-shard операций и singleflight на `ShardMoved`:**
  - Передавать `expected_epoch` во все multi-shard запросы (`admit_due_msg5`, `claim_due_s4`, `list_actor_addresses`, `receipt`, `dirty_keys`, `cancel_schedule`, `durable_diagnostics`) и фильтровать строки по активному `fence.range` шарда, исключая двойное срабатывание таймеров в окне до `PruneKeyRange`.
  - В `ClusterDurableHost`: singleflight (`Notify`/shared future) на `refresh_routing_table()` + экспоненциальный backoff с джиттером на `ShardMoved` + ретрай транзиентных ошибок Shard 0 в пределах `deadline`.
  - Заменить линейный `O(shards)` скан в `RoutingTable::route_key` на бинарный поиск (`partition_point`), не дёргать `register_shard_voters_hint` (write-lock) на каждом чтении/записи.
  - В `ClusterMigrationCoordinator`: использовать монотонный `lease_id` + логическое время/TTL из метаданных, реально применять `cooldown_ms` и чистить истекшие `migration_leases`.

### 2.5 Перепроектирование `DurableSagaCoordinator` и `LedgerAccountClient` (`saga.rs`)
- **Устранить inbox wedge (`SequenceMismatch`):** перевести `LedgerAccountClient` и `persist_envelope` на стандартный цикл обработки головы inbox (`peek_head -> claim_owner -> apply -> complete_turn_guarded`) с ретраем `StaleOwner` и обновлением `owner_epoch` — никаких прямых `complete_turn(expected_seq = my_admitted_seq)` поверх чужих неразобранных сообщений.
- **Рабочий `SAGA_TIMEOUT_HANDLER`:** реализовать и зарегистрировать обработчик `SAGA_TIMEOUT_HANDLER` в `ClusterWorkerPool`, который при срабатывании таймаута переводит незавершённую сагу в компенсацию (`Compensating -> VoidHold -> Compensated`) без клина inbox.
- **Строгая сохранность двойной записи:**
  - Перед вызовом `VoidHold` атомарно фиксировать переход саги в `SagaPhase::Compensating` в `StepJournal` (гарантия, что после крэша resume пойдёт строго по ветке `VoidHold`, а не `ConfirmHold` — исключает «создание денег»).
  - Запретить или корректно поддержать `from_account == to_account` (ключ холда `(transfer_id, HoldSide::Debit | Credit)` + проверка `amount > 0` + `checked_add` вместо `saturating_add`).
  - Персистить переходы между `confirm_debit` и `confirm_credit`; при неисправимой ошибке компенсации переводить сагу в `CompensationFailed` / DLQ с алертом.
  - Исправить документацию (`crates/cluster-store/README.md`: убрать несуществующую ссылку `src/worker_pool.rs` и ложное упоминание `AwakeableRegistry` либо реально подключить `Awakeable` для ожидания внешних шагов).

### Ворота Фазы 2
- Все тесты `p0_v05_store_split_saga_regressions` и `p0_v05_net_disk_regressions` (часть disk/WAL) зелёные.
- `cargo test --locked -p relega-cluster-store`, `cargo relega graph`, `cargo deny check` зелёные.

---

## Фаза 3 — SWIM, транспорт, mTLS, `graceful_drain`, `delivery` и `automigrate` (`crates/cluster-net`)

**Цель:** устранить сбои детектора отказов, гонки соединений, утечки ресурсов и неработающий `graceful_drain`.

### 3.1 SWIM Membership (`placement.rs`, `node.rs`)
- **Честный переход `Suspect -> Dead` (`node.rs:5745-5764`):** удалить `clear_peer_suspicion_and_backoff` из ветки успешного `mpsc::send` для `SwimGossip`! Снимать подозрение и сбрасывать backoff **только** при получении реального `SwimAck`, валидного inbound-кадра от пира или успешного нового handshake.
- **Корректность incarnation (`placement.rs`, `wire.rs`, `node.rs`):**
  - Запретить `mark_alive(peer)` и `update_peer_addr(peer)` инкрементировать `incarnation` *чужой* ноды; ввести отдельный локальный `addr_epoch` для DNS-обновлений и передавать `incarnation` + `state` прямо в `WireFrame::Hello` / `JoinAck`.
  - В `merge_peer` обновлять собственный `incarnation = max(self_inc, seen_inc) + 1` при любом расхождении.
  - Разрешить переход `Draining -> Dead` после таймаута/обрыва и применять `is_peer_backed_off` к `Draining` пирам, чтобы ушедшие поды не пинговались бесконечно.
- **Таймауты и лимиты косвенного пробинга:** сделать `indirect_probe_timeout >= 2 * swim_probe_timeout + margin` и ограничить входящие `SwimPingReq` семафором (убрать unbounded detached spawns).

### 3.2 Транспорт, пул соединений, mTLS и утечки (`node.rs`, `wire.rs`, `tls.rs`, `config.rs`)
- **Приоритетные очереди (`wire.rs:413-427`):** перевести `RpcBody::FetchSnapshotChunk` и `RpcResult::SnapshotChunk` на `bulk_tx` (`is_control_priority() == false`), чтобы многосотенмегабайтные снэпшоты реально не блокировали Paxos и SWIM.
- **Устранение гонок соединений и утечек задач:**
  - Ввести детерминированный tie-breaker при одновременном встречном dial (`self_id < peer_id` сохраняет outbound, обратный закрывается под общим `peer_dial_lock`).
  - Прокинуть `evict_rx` в `writer_task`, корректно закрывать TLS (`shutdown().await` / `close_notify`) вместо `writer_task.abort()`.
  - Убрать unbounded spawn-pileup в `dispatch_send_action` (учитывать `is_peer_backed_off`, единый per-peer dialer task, без обгона `try_send` и переупорядочивания фреймов).
  - При `WireError::Oversized` в `writer_task` логировать `warn!` и немедленно фейлить соответствующий RPC-waiter вместо молчаливого `continue`.
  - Регистрировать **все** фоновые задачи узла в едином `CancellationToken` / `JoinSet` для гарантированной остановки в `ClusterNode::shutdown()`.
  - Добавить `Drop`-гварды для `rpc_waiters` и `read_waiters` (отмена/таймаут клиента немедленно чистит `rpc_waiters`, `driver.read_waiters` и `replica.pending_reads`).
- **mTLS hardening (`tls.rs`, `node.rs`, `config.rs`):**
  - В `build_tls_snapshot` проверять `certified_key.keys_match()` (отклонять несогласованную пару cert+key без поломки действующего снапшота); для определения изменений файла сверять SHA-256 содержимого, а не `(mtime, len)`.
  - Сериализовать `ReloadableTlsMaterial::reload` под write-lock (убрать гонку `next_gen`); перенести чтение файлов в `run_tls_reload_loop` на `spawn_blocking`; добавить опцию контролируемой ротации живых соединений после смены CA/leaf-сертификата и поднять логирование ошибок перезагрузки с `debug!` до `warn!`/`error!`.
  - Расширить ASN.1 DER парсер проверкой `cluster_id` и (опционально) `NodeRole` (`voter` / `worker`) в SAN/CN, запрещая воркеру выдавать себя за вотера в `Hello`/`SwimGossip`.
  - Перевести `run_dns_refresh_loop` на параллельный `JoinSet` по сидам (убрать HOL-блокировку), унифицировать парсинг в `config.rs` через `SeedEndpoint::parse` и отклонять `node_id == 0` в `RELEGA_CLUSTER_VOTERS`.
- **Leader-forwarding безопасность (`node.rs:1468-1695`):**
  - Не ре-пропозить локально неидемпотентный `OpaqueLog` при истечении короткого 2s форвардинг-таймаута (возвращать `ClusterError::Unknown` или прикреплять клиентский idempotency-ключ / продлевать до `rem`, переключаясь только по явному `NotLeader` или разрыву соединения).

### 3.3 `graceful_drain`, `ExternalDeliveryWorker`, `AutoMigrationController`, `worker.rs`/`entity.rs`
- **`graceful_drain` (`node.rs:1207-1305`):**
  - Для `NodeRole::Worker` получать список шардов из кластерной топологии/метаданных (не только `hosted_shards()`), передавать все принадлежащие воркеру акторы с реальной проверкой `reserve_handoff_on_peer`, `free_capacity > 0`, `capabilities`, оставшегося `deadline` и явным возвратом ошибок.
  - Для `Voter` проверять, что этот узел действительно был лидером шарда, и дожидаться подтверждения смены лидера (`known_leader != self`) перед инкрементом `leaders_transferred`.
- **`ExternalDeliveryWorker` (`delivery.rs`):**
  - В `reconcile_unknown`: при `Outcome::Rejected(StaleOwner)` возвращать `Err(StaleOwner)` и не трогать локальный `ClaimState::Unknown`.
  - Проверять результат `ReleaseIntentClaim` на `DeliveryOutcome::Rejected`, добавить явный таймаут на `receiver.deliver(...)` и единый `Instant` дедлайна на весь `dispatch_head`; чистить `Delivered` из `claims.wal` при `StaleOwner`.
  - Передавать реальный `operator_id` в `ReconciliationAuth` (убрать захардкоженный `"authorized_operator"`).
- **`AutoMigrationController` (`automigrate.rs`), `worker.rs`, `entity.rs`:**
  - Создавать `MigrationCancelGuard` *сразу* после `reserve_handoff_on_peer` (до `acquire_lease`), прокидывать единый remaining deadline, обновлять `chat.owner_node` на `Migrated`/`MovedBack`, и при `Err(ClusterError::Unknown)` от `Activate` сначала перечитывать состояние через `ReadIndex` перед `Abort`.
  - Добавить drop-guard после `Command::Begin` в `ClusterWorkerHost::step_*`, проверять `ticket.seq()` против `view.inbox[0]`, убрать ограничение `u8 % shard_count` в `ClusterAggregate::shard_for`.

### Ворота Фазы 3
- Все тесты `p0_v05_net_disk_regressions` зелёные.
- `cargo test --locked -p relega-cluster-net`, `turmoil_chaos`, `just check` зелёные.

---

## Фаза 4 — Масштабирование производительности на многошардовой продакшн-нагрузке

**Цель:** устранить деградацию многошардовой пропускной способности (`2,696 -> 575 ops/s`) и дрейф `p99` на длительном soak (`107 -> 829 ms`), добившись реального горизонтального масштабирования на `OpaqueLog + redb`.

### 4.1 Асинхронная батчированная материализация `redb` (как в Restate/RocksDB)
- **Вынести `RedbShardStore::apply_batch` из async `run_voter_shard`:**
  - Консенсус-цикл шарда после `Action::Applied` передаёт `(slot, entries, reply_tx)` в выделенный per-shard / striped blocking **Applier** канал.
  - Applier дренирует **все** готовые последовательные слоты `[s, s+1, ..., s+k]` из канала и применяет их в **одной** `redb::WriteTransaction` (group-commit на уровне state machine).
  - Добавить настраиваемую политику `RedbDurabilityMode`:
    - `WalBackedCheckpoint` (рекомендуемый продакшн-режим, как в Restate/RocksDB): слоты применяются с `redb::Durability::None` (100% durability уже гарантирована `F_FULLFSYNC`/`fdatasync` в Paxos WAL!), а `redb` сбрасывается на диск (`Durability::Immediate` checkpoint) периодически и строго перед компакцией Paxos WAL (`base_slot <= redb_checkpointed_slot`). При рестарте после power-cut `redb` открывается на последнем checkpoint и детерминированно реплеит хвост Paxos WAL с `applied_slot + 1`.
    - `ImmediatePerBatch` (строгий режим с двойным fsync, для сравнения и критичных инвариантов).
  - Оптимизировать горячий путь `redb_apply.rs`: открывать таблицы **один раз** на транзакцию (убрать ~6,000 открытий таблиц в цикле `prune_expired_receipts_wtx`), поддерживать счётчики/флаги `dirty_keys` инкрементально без JSON-десериализации всего inbox/outbox на каждую запись.

### 4.2 Снятие узких мест `NodeGroupWal`, сети и многошардовости (`disk.rs`, `node.rs`, `wire.rs`)
- **Шардированный `NodeGroupWal` (WAL stripes):** вместо 1 глобального OS-потока при `shards > 1` использовать `wal_stripes = min(num_cpus, 4)` независимых WAL-групп (`shard % wal_stripes`), каждая со своим потоком и сегментированным файлом. Вынести тяжёлые `ReplaceImage` (компакции) в отдельный фоновый I/O-пул, чтобы 4× `sync_all()` компакции не замораживали горячий путь записи соседних шардов.
- **Адаптивный батчинг и честный пайплайнинг (`node.rs`):**
  - В `launch_pipelined_proposals`: убрать искусственный `1.5 ms` linger при пустом пайплайне (первый пришедший запрос запускается за `0 ms`; пока идёт `Persist`/RTT, следующие запросы естественно копятся в `admit_queue` и уходят единым батчем на следующем шаге — нулевая задержка на низкой нагрузке и максимальный батчинг под нагрузкой!).
  - Позволить `launch_pipelined_proposals` заполнять окно пайплайна без полной остановки на каждом локальном `Persist` там, где `LogReplica` готов батчить `Vote` в один WAL-write.
  - В `NodeGroupWal` не смешивать non-sync `WalDelta::Commit` с `Vote` в счётчике `GROUP_WAL_COALESCE_TARGET = 8` и не заставлять `Commit` ждать `1.2 ms`.
- **Сетевой слой без `BiLock` и HOL-blocking (`node.rs`, `wire.rs`):**
  - Обернуть `ReadHalf` в `BufReader` (1 syscall на пачку фреймов вместо 3 unbuffered reads по 1/10/N байт) и исследовать разделение TCP-потоков или отдельные control/bulk соединения для снятия `BiLock`-конкуренции под нагрузкой 64–256 шардов.
  - В `run_peer_reader`: не делать blocking `tx.send().await` в медленный шард (использовать `try_send` + per-shard bounded overflow/coalescing или отдельный роутер, чтобы 1 медленный шард не тормозил остальные 255).
  - Перевести `node.peers` и `node.known_leaders` на `RwLock` (или `ArcSwap`/sharded map) и писать в `known_leaders` только при реальном изменении лидера.
  - Добавить inline batching fast-path для `RpcBody::ProposeOpaque` (паритет с `RpcBody::Propose`).
  - Добавить `RpcResult::NotLeader` в `handle_read_chat_rpc` и `handle_query_opaque_rpc`, и исправить `merge_leader_hints` (обновлять по `(ballot/epoch)`, а не `or_insert`).
  - Заменить синхронный 200ms `Event::Sync`-шторм по всем 256 шардам на event-driven catch-up + джиттерированный редкий anti-entropy (1–2s на шард, размазанный во времени).
- **Admission Control & Backpressure:**
  - Распространить `max_pending_admits` + байтовый лимит `max_pending_bytes` на `Command::OpaqueLog` (сейчас полностью обходит бэкпрешр!).
  - Ввести per-peer fair semaphore на входящие RPC и ограничить каналы `control_queue`, `persist_done_tx` и `DiskWriterPool` с явной ошибкой `ClusterError::Overloaded`.

### Ворота Фазы 4
- Честный многошардовый бенч (`OpaqueLog + redb` + mTLS 1.3 + `fsync`):
  - Пропускная способность `3v_16shards_redb` и `3v_64shards_redb` (при масштабированном concurrency) **выше** `3v_1shard_redb` (реальное горизонтальное масштабирование, а не просадка в 4.7×).
  - `3v_1shard_redb` (`ClusterDurableHost` `admit + complete_turn_guarded`) — прирост `>= 2.5×` относительно базового замера Фазы 0.
  - 10-минутный soak (`RELEGA_SOAK_SECS=600`): **0 ошибок** (вместо 3), стабильный `p99` без 8× дрейфа, плоские RSS/FDs/диск (включая сегментированный `NodeGroupWal`).

---

## Фаза 5 — Продвинутый консенсус, Tiered Snapshots & Production Day-2 Ops

**Цель:** закрыть функциональный разрыв с Restate, OpenRaft, TigerBeetle и довести Kubernetes-развёртывание до реальной эксплуатации.

### 5.1 Эксплуатационный консенсус (`crates/cluster`, `crates/cluster-net`)
- **PreVote:** перед повышением `ballot` и отправкой `Prepare` кандидат рассылает `PrePrepare(ballot)` (read-only, не меняет `disk.promised`, 0 WAL-записей); фолловеры отказывают, если слышат активного лидера в пределах election holdoff — изолированный/отставший узел больше не срывает стабильного лидера при возвращении в кластер.
- **Non-voting Learners (активная репликация до промоушена):**
  - Добавить `learners: BTreeSet<NodeId>` в `VoterConfig` (или метаданные шарда): лидер активно реплицирует `Learn`/`LearnRange` на learners без учёта в кворуме.
  - `ReconfigureJoint` проверяет catch-up gate (новый узел догнал `last_slot - max_lag`), исключая остановку кворума при добавлении пустой ноды.
- **True Follower Reads:** `ReadIndex` на фолловере форвардит `ReadIndexRequest` на лидера, получает `(at_slot)` после подтверждения кворума на лидере, ждёт локального `applied_slot >= at_slot` на фолловере и отвечает локально из своего `redb` — **0 WAL-записей, 0 кражи лидерства**.
- **Batched `LearnRange` catch-up:** отправка пачек до `K` слотов (или `N` KiB) в одном сетевом RTT вместо текущего 1 слот/RTT.

### 5.2 Tiered Snapshot Archive & PITR (`crates/cluster-store` + опциональный адаптер)
- Ввести чистый трейт `SnapshotArchiveStore` в `relega-cluster-store` (с `LocalFsArchiveStore` и `InMemoryArchiveStore` для DST/crash-тестов; S3-совместимый адаптер — опциональный изолированный крейт, чтобы не трогать `Build::ClusterStore`).
- Автоматическая фоновая выгрузка MVCC-снэпшотов `redb` + метаданных слота/CRC32 и сегментов WAL в архив.
- Команды/API консистентного **Backup** и **Point-in-Time Recovery (PITR)** восстановления шарда на заданный `slot` или `timestamp_ms`, плюс быстрый бутстрап нового Learner из архива без нагрузки на лидера.

### 5.3 Observability, Security и Kubernetes Day-2 (`crates/cluster-net`, `crates/cluster-store`, `crates/inspect`, `deploy/`)
- **Метрики (`metrics 0.25`) и структурированное логирование (`tracing`):**
  - Полный набор Prometheus-метрик в `cluster-net` и `cluster-store`: `relega_paxos_commit_duration_seconds`, `relega_paxos_wal_fsync_duration_seconds`, `relega_paxos_batch_size`, `relega_paxos_leader_changes_total`, `relega_read_index_duration_seconds`, `relega_redb_apply_duration_seconds`, `relega_redb_lag_slots`, `relega_wal_segment_bytes`, `relega_swim_peer_state`, `relega_backpressure_rejected_total`, `relega_tls_reloads_total`, `relega_split_phase_duration_seconds`.
  - Структурированные `info!`/`warn!`/`error!` логи на всех критических переходах (смена лидера, `Suspect`/`Dead`, компакция, сплит, `Halted`, ошибки TLS reload, `Oversized`, перегрузка).
  - Подключить новые метрики/состояния (learners, split progress, `redb` lag, WAL segments, archive status) в `relega-inspect` и Grafana-дашборд `deploy/grafana/`.
- **Исправление Kubernetes Helm-чарта и Docker (`deploy/`):**
  - Починить mTLS CSI (согласовать CN/SAN `relega-node-{ordinal+1}.<clusterId>.relega` с `tls.rs`, добавить шаблоны `Issuer`/`Certificate` или `initContainer` для per-pod секретов с `0440` и корректным `fsGroup`/owner для UID `10001`).
  - Разделить HTTP-пробы: `/livez` (процесс/runtime жив, никогда не падает от потери кворума), `/readyz` (кворум + `redb` догнал слот), плюс `startupProbe` для длительного реплея больших PVC.
  - Встроить мини-подкоманду `relega-drain` (или бинарный флаг `--drain`) в cluster-образ, чтобы `preStop` не зависел от `/bin/sh` + `curl` в `distroless`, не глотал ошибки через `|| true`, передавал `drainGraceSecs` и поддерживал `allow_mutations` / отдельный drain-токен.
  - Вычислять `PDB minAvailable: {{ add (div .Values.replicaCount 2) 1 }}` динамически (работает для 3, 5, 7 вотеров).
  - Добавить `RELEGA_REQUIRE_EXISTING_DISK` (по умолчанию `true` при `persistence.enabled: true` и запрет запуска вотеров на `emptyDir` в prod-профиле), плюс полную конфигурацию env-переменных в `ClusterEnvConfig`.
  - Убрать порт `inspect` (`9091`) из основного `Service` (вынести в отдельный внутренний admin-Service с обязательным Bearer/mTLS), добавить `NetworkPolicy`, `ServiceAccount` (`automountServiceAccountToken: false`), дефолтные `podAntiAffinity` / `topologySpreadConstraints` и **AZ/rack-aware placement** (`zone`/`rack` в `PeerRecord`, `placement.rs`).

### Ворота Фазы 5
- `helm lint deploy/helm/relega`, `helm template` с проверками `perPodSecret` + `csi` + `replicaCount=5` + `NetworkPolicy` + `PDB=3`.
- E2E-тесты PreVote, Learner promotion, Follower Reads (0 WAL writes), `LearnRange`, Backup/PITR, и Prometheus `/metrics` экспорт всех кластерных метрик.

---

## Фаза 6 — Глубокая 5-уровневая верификация без «театра»

**Цель:** закрыть все обнаруженные слепые зоны верификации, чтобы ни один класс багов из Фаз 1–3 больше не мог пройти незамеченным.

### Уровень 1 — TLA+ / TLC и строгий `TraceSpec` (`specs/tla/`)
- **`RelegaConsensus.tla`:** разделить `ReadIndex` на асинхронные `ReadHeartbeat` / `ReadHeartbeatAck`, смоделировать `cold_reads` с барьером, `LeaderLease` с follower holdoff, `PreVote`, `TransferLeadership`, `decided_buffer`, `Reject` и `displaced_local`.
- **`RelegaReconfigCompaction.tla`:** перейти от single-slot к multi-slot `accepted_window`, смоделировать `InstallSnapshot` с сохранением будущих голосов, pipeline barrier на `ReconfigureJoint`, `Learners` и повторные компакции несколькими вотерами.
- **`RelegaOwnershipHandoff.tla`:** добавить `ReplayDeadLetter`, `AutoDeadLetter`, `PruneReceipts`, `ClaimIntent` ретраи и строгий `owner_epoch` на `Ack`.
- **`RelegaConsensusLiveness.cfg`:** включить конкурирующих пропозиторов, рестарты и проверку liveness `ReadIndex`.
- **`RelegaConsensusTrace.tla`:** проверять полное равенство состояния (содержимое лога, `promised` целиком, `accepted_window`, `steadyBallot`, `lastSteadySlot`) на многолидерных трассах с дуэлями, `Reject`, `cold_reads` и реконфигами.

### Уровень 2 — Честный VOPR DST (`crates/cluster/tests/dst_chaos.rs`, `sim.rs`)
- **Строгий linearizability-оракул:** заменить медиану `disk.last_slot()` на глобальный `client_observed_committed_slot` (каждый `Applied { local: true }` поднимает нижнюю границу для всех последующих `ReadReady`).
- **Реальные кодек и дисковый snapshot в `sim.rs`:** прогонять `encode_message`/`decode_message` и `encode_durable`/`decode_durable` (включая симуляцию `replace_snapshot` + обрезку `.wal`), инъекцию **bit-flip / битых кадров** и байтово-разорванных WAL-хвостов.
- **Снятие искусственных ограничений:** не отключать clock-skew и VM-freezes при `use_lease == true`; включить полный хаос (партишны, дропы, дуэли, пайплайнинг) **во время** `3->5->3->3` реконфигов; добавить в DST `TransferLeadership`, `PreVote`, `Learners`, `LogReplica`, `AutoDeadLetter` и multi-shard сценарий.
- **Усиление BFS:** включить волатильное состояние (`rounds`, `steady_ballot`, `decided_buffer`, `cold_reads`) в `BfsKey`, проверять multi-slot (2–3 слота) с крэшами разных вотеров.

### Уровень 3 — Multi-Seed `turmoil` + Unified Crash-FS (`turmoil_chaos.rs`, `turmoil_crash_sim.rs`)
- Расширить `turmoil_crash_sim.rs` с 1 сида до параметризованной матрицы (`32` сида в PR / `256` в nightly):
  - `power_cut` **активного лидера** и фолловеров **в середине** `split_shard`, `merge_shards`, `DurableSaga`, `compaction`, `InstallSnapshot` и `NodeGroupWal` ротации (все динамические шарды — строго через `UnifiedCrashFs`, ноль обхода на реальный `TempDir`!).
  - Тест режима `RedbDurabilityMode::WalBackedCheckpoint` под жёстким `power_cut` (проверка, что реплей Paxos WAL поверх старого `redb`-чекпойнта восстанавливает 100% закоммиченных ключей).
- В `turmoil_chaos.rs`: multi-shard с `NodeGroupWal`, строгая проверка перехода `Suspect -> Dead`, `graceful_drain` воркера и `PreVote` против изолированного узла.

### Уровень 4 — Настоящий Multi-Process Jepsen / Vörtex + Linux Kernel Nemesis + Helical Bitrot
- **Убрать весь «театр» в `crates/cluster-store/tests/jepsen_vortex.rs`:**
  - **Porcupine:** несколько конкурентных клиентов на **один и тот же** ключ, маршрутизация клиентов через `ProxyNemesis`, моделирование неопределённых (`Unknown`/timeout) записей как открытых интервалов `[invoke_ns, ∞)` (плюс проверка без переполнения битовой маски для больших компонент).
  - **Elle:** удалить глобальный `AsyncMutex`! Запустить по-настоящему перекрывающиеся конкурентные транзакции (`AtomicBatch` + `DurableSaga` + `ClusterDurableHost`) с реальными переводами между `elle:a/b/c` и проверкой циклов `G0`/`G1a`/`G1b`/`G1c`/`G2-item` + строгого сохранения суммы балансов.
  - **Nemesis:** бить `SIGKILL` и `SIGSTOP` по **активному лидеру** (определяемому динамически), проверять потерю и возврат большинства (3/5 → 2/5 → 3/5), гонять сплит шарда и саги **под** `SIGKILL`/партишнами, тестировать outbox delivery самого `ClusterDurableHost` под `SIGKILL` воркера.
  - **`tmpfs ENOSPC`:** подключить `RedbShardStore` и `NodeGroupWal` на 4 MiB `tmpfs`, доказать переход в `Halted`, отсутствие тихой потери слотов и чистое восстановление после освобождения места.
  - **Helical Fault Injection (вдохновлено TigerBeetle):** отдельный тест, случайно портящий биты в `.wal`, `.snap`, `node_group.wal` и `.redb` на 1 из 3 (и 2 из 5) вотеров → проверка, что контрольные суммы обнаруживают коррупцию, узел не отдаёт битые данные и восстанавливается с живого кворума.
  - **Rolling Upgrade тест (`v3 <-> v4`):** реальный живой смешанный кластер из узлов с переговорным `wire_version` + проверка без потери записей.
- **Починить `scripts/jepsen-linux.sh`:** заменить фиктивное правило `iptables ... --dport 1` на реальные динамические `iptables`-разрывы по фактическим портам запущенных voter-процессов (асимметричный разрыв лидера от части фолловеров) + `tc netem`.

### Уровень 5 — Честные бенчмарки и Soak (`cluster_store_bench.rs`)
- Отдельные таблицы для `Command::Admit` (чистый консенсус) и `ClusterDurableHost` (`OpaqueLog + redb`) на 1/16/64/256 шардах, плюс прогон с реалистичным WAN/multi-AZ RTT (`tc netem delay 2ms 0.5ms`).
- Soak (`RELEGA_SOAK_SECS=600` локально / `14400` nightly) с жёсткими assertions на: `0` неожиданных ошибок данных, отсутствие дрейфа `p99` > `2×` от прогретого окна, плоские RSS, FDs и суммарный размер `NodeGroupWal` + `.snap` + `.redb`.

---

## 7. Сводка целевых ворот (до запуска `/goal` уточним пороги)

| Проверка / Метрика | Целевой критерий |
| :--- | :--- |
| Красный сьют Фазы 0 (`p0_v05_*`) | 100% воспроизводили баги на `4d8432f` → 100% PASS после Фаз 1–3 |
| Уровень 1 (TLA+ / TLC + строгий `TraceSpec`) | 0 нарушений safety/liveness, включая multi-slot `accepted_window`, `cold_reads`, `LeaderLease`, `PreVote`, `Learners` |
| Уровень 2 (VOPR DST, `256` PR / `10,000` nightly) | 0 нарушений строгого `client_observed` оракула при `codec`/disk-snapshot, bitflip, clock skew и реконфигах под хаосом |
| Уровень 3 (`turmoil` + `UnifiedCrashFs`, `32`+ сидов) | 0 нарушений при `power_cut` лидера в середине split/merge/saga/compaction/`NodeGroupWal` и `WalBackedCheckpoint` |
| Уровень 4 (Jepsen + Linux `iptables`/`tc netem`/`tmpfs ENOSPC` + Helical Bitrot) | 0 нарушений конкурентного Porcupine (с открытыми интервалами) и Elle (без `AsyncMutex`, реальные переводы), 0 дублей outbox, 0 тихих потерь на `redb ENOSPC`/bitrot |
| Уровень 5 (честные `OpaqueLog + redb` бенчмарки + Soak) | `3v_16shards_redb` и `3v_64shards_redb` масштабируются **выше** `3v_1shard_redb`; `>= 2.5×` ускорение `ClusterDurableHost` vs baseline Фазы 0; 10-мин soak с `0` расхождений, без дрейфа `p99` и плоским `NodeGroupWal` |
| Рабочие инварианты | `just check`, `cargo relega graph`, `cargo deny check`, `cargo relega style`, `helm lint`, ESP32 `--release` |

---

## 8. Вопросы на согласование перед проработкой под `/goal`

1. **`LeaderLease`:** делать полноценный follower election holdoff + send-time anchoring сразу в Фазе 1, или временно убрать `LeaderLease` до внедрения `PreVote` в Фазе 5 (оставив кворумный `ReadIndex`, который уже даёт `p99 ~ 0.48 ms` на loopback)?
2. **Дефолтный режим durability `redb` (`RedbDurabilityMode`):** делать `WalBackedCheckpoint` (`Durability::None` + periodic/pre-compaction `Immediate` checkpoint поверх `fsync` Paxos WAL) режимом по умолчанию для `RedbShardStore` (как в Restate/RocksDB), или оставить `ImmediatePerBatch` по умолчанию, а `WalBackedCheckpoint` — opt-in?
3. **Объём первой волны `/goal`:** идти целиком по Фазам 0–6 за один большой прогон или разбить на две волны:
   - **Волна A (Фазы 0, 1, 2, 3 + обновлённые Levels 1–4):** закрыть все P0/P1 баги и сделать честную глубокую верификацию;
   - **Волна B (Фазы 4, 5 + Level 5):** многошардовый перфоманс, PreVote/Learners/Follower Reads, S3 Archive/PITR, Prometheus-метрики и Helm/K8s Day-2?
4. **Tiered S3 Archive / PITR:** достаточно ли на этом этапе чистого трейта `SnapshotArchiveStore` + `LocalFsArchiveStore` + PITR-движка в `relega-cluster-store`, или сразу добавлять отдельный S3-совместимый крейт (например, `relega-cluster-archive-s3` с тестами против MinIO/mock)?
5. **Совместимость wire-формата:** добавлять ли `WIRE_VERSION = 4` с реальным тестом rolling upgrade `v3 <-> v4` (для `PreVote`/`LearnRange`/`Hello.incarnation`/`epoch`), либо оставить эволюцию в рамках capability-флагов `v3`?
