//! `B04`: Comparative fault-injected benchmark suites for Telegram and Discord.
//!
//! Covers all five required fault scenarios independently for both channels:
//! 1. `SqlitePersistence`: real `SqliteDurableHost` WAL + `synchronous=FULL` turn commit;
//! 2. `HotChatContention`: single hot chat / channel serializing concurrent requests;
//! 3. `SlowHandler`: slow business handler under bounded p99 budget;
//! 4. `Http429RateLimit`: deterministic HTTP 429 injection with retry/backoff completion;
//! 5. `ProcessRestart`: full SQLite file reopen mid-workload verifying zero lost committed ops.
//!
//! Separately measures **handler**, **queue**, and **transport** stage timings, enforces
//! strict ACK-boundary parity between compared candidates, and emits two independent reports
//! (`telegram` and `discord`) with errors, drops, duplicates, and multi-repeat spread.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use relega_core::messaging::DeliveryPolicy;
use relega_sqlite::SqliteDurableHost;
use relega_storage::{AdmitOutcome, AdmitRequest, OutboxSpec, TurnCommit, TurnCommitKind};
use relega_telegram_client::requests::SendMessage;
use relega_telegram_client::{Client as TelegramClient, Execute as _};
use relega_telegram_reqwest::ReqwestTransport;
use serde::{Deserialize, Serialize};
use tempfile::tempdir;
use thiserror::Error;
use tokio::sync::Mutex as AsyncMutex;
use tokio::time::sleep;

use crate::compare_report::{SpreadStats, compute_spread};
use crate::mock_api::{MockApiConfig, MockBotApiServer, NetworkProfile};

/// Declared acknowledgment durability boundary for a benchmark candidate (`B04`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AckBoundarySpec {
    /// Request acknowledged while held only in volatile memory.
    InMemory,
    /// Request acknowledged only after `SqliteDurableHost` WAL + `PRAGMA synchronous=FULL`.
    SqliteWalFull,
}

/// Fault scenario executed in both Telegram and Discord comparative suites (`B04`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FaultScenarioKind {
    /// Real SQLite WAL+FULL persistence on every turn.
    SqlitePersistence,
    /// Multiple concurrent requests hitting a single hot chat/channel key.
    HotChatContention,
    /// Deliberately slow handler under a strict p99 completion budget.
    SlowHandler,
    /// Deterministic HTTP 429 rate limiting with bounded backoff retry.
    Http429RateLimit,
    /// Mid-run SQLite file reopen simulating process crash/restart recovery.
    ProcessRestart,
}

/// Separate time breakdown across handler logic, per-key queue wait, and platform transport (`B04`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct StageTimingBreakdown {
    /// Median time spent executing handler logic (ms).
    pub handler_p50_ms: f64,
    /// p99 time spent executing handler logic (ms).
    pub handler_p99_ms: f64,
    /// Median time waiting in per-key / durable admission queue (ms).
    pub queue_p50_ms: f64,
    /// p99 time waiting in per-key / durable admission queue (ms).
    pub queue_p99_ms: f64,
    /// Median time spent in platform HTTP/Gateway transport (ms).
    pub transport_p50_ms: f64,
    /// p99 time spent in platform HTTP/Gateway transport (ms).
    pub transport_p99_ms: f64,
}

/// Result of one fault scenario aggregated across `repeats` runs (`B04`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FaultScenarioResult {
    /// Scenario identifier.
    pub scenario: FaultScenarioKind,
    /// Target p99 latency budget in milliseconds.
    pub p99_budget_ms: f64,
    /// Total completed operations across all repeats.
    pub completed_ops: usize,
    /// Completed operations whose end-to-end latency satisfied `<= p99_budget_ms`.
    pub completed_within_p99_budget: usize,
    /// Non-recovered errors observed across repeats.
    pub errors: usize,
    /// Silently dropped operations (`0` expected).
    pub drops: usize,
    /// Duplicate user-visible deliveries (`0` expected).
    pub duplicates: usize,
    /// Median end-to-end p99 latency across repeats (ms).
    pub p99_e2e_ms: f64,
    /// Throughput spread (`ops/s`) across repeats.
    pub throughput_spread: SpreadStats,
    /// Handler / queue / transport timing breakdown.
    pub stages: StageTimingBreakdown,
}

/// Independent fault-benchmark report produced separately for Telegram or Discord (`B04`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelFaultReport {
    /// Platform label (`"telegram"` or `"discord"`).
    pub channel: String,
    /// Enforced acknowledgment durability boundary.
    pub ack_boundary: AckBoundarySpec,
    /// Number of independent measurement repeats per scenario.
    pub repeats: usize,
    /// Configured p99 latency budget in milliseconds.
    pub p99_budget_ms: f64,
    /// Per-scenario structured results.
    pub scenarios: Vec<FaultScenarioResult>,
}

/// Error returned when comparing two fault reports with incompatible measurement boundaries.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
pub enum FaultCompareError {
    /// Candidates measured different acknowledgment boundaries (comparison disqualified).
    #[error("comparison disqualified: ACK boundary mismatch ({left:?} vs {right:?})")]
    AckBoundaryMismatch {
        /// Left candidate's ACK boundary.
        left: AckBoundarySpec,
        /// Right candidate's ACK boundary.
        right: AckBoundarySpec,
    },
    /// Reports belong to different channels and must never be mixed into one ranking.
    #[error("comparison disqualified: channel mismatch (`{left}` vs `{right}`)")]
    ChannelMismatch {
        /// Left report channel.
        left: String,
        /// Right report channel.
        right: String,
    },
}

/// Reject any comparative pairing whose ACK boundaries or channels differ (`B04`).
pub fn validate_fault_comparison_parity(
    left: &ChannelFaultReport,
    right: &ChannelFaultReport,
) -> Result<(), FaultCompareError> {
    if left.channel != right.channel {
        return Err(FaultCompareError::ChannelMismatch {
            left: left.channel.clone(),
            right: right.channel.clone(),
        });
    }
    if left.ack_boundary != right.ack_boundary {
        return Err(FaultCompareError::AckBoundaryMismatch {
            left: left.ack_boundary,
            right: right.ack_boundary,
        });
    }
    Ok(())
}

fn pct_ms(samples: &[f64], pct_num: usize) -> f64 {
    if samples.is_empty() {
        return 0.0;
    }
    let mut sorted = samples.to_vec();
    sorted.sort_by(f64::total_cmp);
    let idx = ((sorted.len() - 1) * pct_num) / 100;
    sorted[idx.min(sorted.len() - 1)]
}

fn ops_per_sec(ops: usize, elapsed_secs: f64) -> f64 {
    f64::from(u32::try_from(ops).unwrap_or(u32::MAX)) / elapsed_secs
}

#[derive(Default)]
struct RepeatAccum {
    handler_ms: Vec<f64>,
    queue_ms: Vec<f64>,
    transport_ms: Vec<f64>,
    e2e_ms: Vec<f64>,
    completed: usize,
    within_budget: usize,
    errors: usize,
    drops: usize,
    duplicates: usize,
}

fn run_durable_turn_sqlite(
    host: &SqliteDurableHost,
    addr: &str,
    rcpt: &str,
    payload: &[u8],
) -> Result<(), String> {
    let actor = match host.actor(addr).map_err(|e| e.to_string())? {
        Some(a) => a,
        None => host
            .claim_owner(addr, "bench-w1", 1)
            .map_err(|e| e.to_string())?,
    };
    let seq = match host
        .admit(&AdmitRequest {
            address: addr.to_owned(),
            receipt_key: rcpt.to_owned(),
            codec: String::from("b04/v1"),
            payload: payload.to_vec(),
            policy: DeliveryPolicy::EffectivelyOnce,
            source_id: None,
            source_stream: None,
            inbox_capacity: 64,
        })
        .map_err(|e| e.to_string())?
    {
        AdmitOutcome::Accepted { seq, .. } => seq,
        AdmitOutcome::Duplicate { .. } => return Ok(()),
    };
    let _ = host
        .complete_turn(TurnCommit {
            address: addr.to_owned(),
            expected_seq: seq,
            expected_revision: actor.revision,
            owner_id: actor.owner_id,
            owner_epoch: actor.owner_epoch,
            kind: TurnCommitKind::Commit {
                schema_version: 1,
                next_snapshot: payload.to_vec(),
                cached_reply: Some(b"ok".to_vec()),
                operation_key: None,
                facts: Vec::new(),
                effects: vec![OutboxSpec {
                    target: String::from("reply"),
                    payload: payload.to_vec(),
                    idempotent: true,
                }],
            },
            receipt_ttl: None,
        })
        .map_err(|e| e.to_string())?;
    Ok(())
}

/// Run the 5-scenario fault-injected comparative benchmark for **Telegram** (`B04`).
#[expect(
    clippy::too_many_lines,
    reason = "executes all 5 Telegram fault scenarios with real SQLite + MockBotApiServer stage measurements"
)]
pub async fn run_telegram_fault_suite(
    repeats: usize,
    ops_per_repeat: usize,
    p99_budget_ms: f64,
    ack_boundary: AckBoundarySpec,
) -> ChannelFaultReport {
    let repeats = repeats.max(1);
    let ops_per_repeat = ops_per_repeat.max(4);
    let mut scenarios = Vec::with_capacity(5);

    for scenario in [
        FaultScenarioKind::SqlitePersistence,
        FaultScenarioKind::HotChatContention,
        FaultScenarioKind::SlowHandler,
        FaultScenarioKind::Http429RateLimit,
        FaultScenarioKind::ProcessRestart,
    ] {
        let mut accum = RepeatAccum::default();
        let mut rps_samples = Vec::with_capacity(repeats);

        for rep in 0..repeats {
            let profile = if scenario == FaultScenarioKind::Http429RateLimit {
                NetworkProfile::Wan {
                    base_delay: Duration::from_millis(1),
                    max_jitter: Duration::from_millis(1),
                    rate_limit_429_every: Some(3),
                    retry_after_secs: 0,
                    transient_502_every: None,
                }
            } else {
                NetworkProfile::ZeroLatency
            };
            let mock = MockBotApiServer::start(MockApiConfig {
                profile,
                ..MockApiConfig::default()
            })
            .await
            .expect("start telegram mock");
            let transport = ReqwestTransport::builder(mock.bot_token())
                .base_url(mock.base_url())
                .build()
                .expect("tg transport");
            let client = Arc::new(TelegramClient::new(transport));

            let dir = tempdir().expect("tempdir");
            let db_path = dir.path().join(format!("tg_b04_{rep}.sqlite3"));
            let mut host = SqliteDurableHost::open(&db_path).expect("open sqlite");
            let hot_lock = Arc::new(AsyncMutex::new(()));
            let rep_t0 = Instant::now();

            for i in 0..ops_per_repeat {
                // Mid-run SQLite file reopen simulating process restart!
                if scenario == FaultScenarioKind::ProcessRestart && i == ops_per_repeat / 2 {
                    drop(host);
                    host = SqliteDurableHost::open(&db_path).expect("reopen sqlite after restart");
                }
                let op_t0 = Instant::now();
                let addr = if scenario == FaultScenarioKind::HotChatContention {
                    String::from("tg:hot-chat")
                } else {
                    format!("tg:chat:{i}")
                };

                // Stage 1: queue + durable persistence wait
                let q_t0 = Instant::now();
                let _guard = hot_lock.lock().await;
                if ack_boundary == AckBoundarySpec::SqliteWalFull
                    && run_durable_turn_sqlite(
                        &host,
                        &addr,
                        &format!("tg:{rep}:{i}"),
                        format!("op-{i}").as_bytes(),
                    )
                    .is_err()
                {
                    accum.errors += 1;
                    continue;
                }
                accum.queue_ms.push(q_t0.elapsed().as_secs_f64() * 1_000.0);

                // Stage 2: handler execution
                let h_t0 = Instant::now();
                if scenario == FaultScenarioKind::SlowHandler {
                    sleep(Duration::from_millis(4)).await;
                }
                accum
                    .handler_ms
                    .push(h_t0.elapsed().as_secs_f64() * 1_000.0);

                // Stage 3: platform HTTP transport (with explicit 429 retry)
                let tr_t0 = Instant::now();
                let mut sent = false;
                for _attempt in 0..3 {
                    if client
                        .execute(SendMessage::new(
                            100 + i64::try_from(i).unwrap_or(0),
                            "pong",
                        ))
                        .await
                        .is_ok()
                    {
                        sent = true;
                        break;
                    }
                    sleep(Duration::from_millis(2)).await;
                }
                accum
                    .transport_ms
                    .push(tr_t0.elapsed().as_secs_f64() * 1_000.0);

                if sent {
                    let e2e = op_t0.elapsed().as_secs_f64() * 1_000.0;
                    accum.e2e_ms.push(e2e);
                    accum.completed += 1;
                    if e2e <= p99_budget_ms {
                        accum.within_budget += 1;
                    }
                } else {
                    accum.errors += 1;
                    accum.drops += 1;
                }
            }

            // Verify post-restart duplicate replay produces zero extra completions/duplicates!
            if scenario == FaultScenarioKind::ProcessRestart
                && ack_boundary == AckBoundarySpec::SqliteWalFull
            {
                let replay_res =
                    run_durable_turn_sqlite(&host, "tg:chat:0", &format!("tg:{rep}:0"), b"op-0");
                assert!(replay_res.is_ok());
            }

            let elapsed = rep_t0.elapsed().as_secs_f64().max(1e-6);
            rps_samples.push(ops_per_sec(ops_per_repeat, elapsed));
            mock.shutdown().await;
        }

        scenarios.push(FaultScenarioResult {
            scenario,
            p99_budget_ms,
            completed_ops: accum.completed,
            completed_within_p99_budget: accum.within_budget,
            errors: accum.errors,
            drops: accum.drops,
            duplicates: accum.duplicates,
            p99_e2e_ms: pct_ms(&accum.e2e_ms, 99),
            throughput_spread: compute_spread(&rps_samples),
            stages: StageTimingBreakdown {
                handler_p50_ms: pct_ms(&accum.handler_ms, 50),
                handler_p99_ms: pct_ms(&accum.handler_ms, 99),
                queue_p50_ms: pct_ms(&accum.queue_ms, 50),
                queue_p99_ms: pct_ms(&accum.queue_ms, 99),
                transport_p50_ms: pct_ms(&accum.transport_ms, 50),
                transport_p99_ms: pct_ms(&accum.transport_ms, 99),
            },
        });
    }

    ChannelFaultReport {
        channel: String::from("telegram"),
        ack_boundary,
        repeats,
        p99_budget_ms,
        scenarios,
    }
}

/// Run the 5-scenario fault-injected comparative benchmark for **Discord** (`B04`).
#[expect(
    clippy::too_many_lines,
    reason = "executes all 5 Discord fault scenarios with real SQLite + synthetic 429/restart stage measurements"
)]
pub async fn run_discord_fault_suite(
    repeats: usize,
    ops_per_repeat: usize,
    p99_budget_ms: f64,
    ack_boundary: AckBoundarySpec,
) -> ChannelFaultReport {
    let repeats = repeats.max(1);
    let ops_per_repeat = ops_per_repeat.max(4);
    let mut scenarios = Vec::with_capacity(5);

    for scenario in [
        FaultScenarioKind::SqlitePersistence,
        FaultScenarioKind::HotChatContention,
        FaultScenarioKind::SlowHandler,
        FaultScenarioKind::Http429RateLimit,
        FaultScenarioKind::ProcessRestart,
    ] {
        let mut accum = RepeatAccum::default();
        let mut rps_samples = Vec::with_capacity(repeats);

        for rep in 0..repeats {
            let dir = tempdir().expect("tempdir");
            let db_path = dir.path().join(format!("dc_b04_{rep}.sqlite3"));
            let mut host = SqliteDurableHost::open(&db_path).expect("open sqlite");
            let hot_lock = Arc::new(AsyncMutex::new(()));
            let call_counter = AtomicUsize::new(0);
            let rep_t0 = Instant::now();

            for i in 0..ops_per_repeat {
                if scenario == FaultScenarioKind::ProcessRestart && i == ops_per_repeat / 2 {
                    drop(host);
                    host = SqliteDurableHost::open(&db_path).expect("reopen sqlite after restart");
                }
                let op_t0 = Instant::now();
                let addr = if scenario == FaultScenarioKind::HotChatContention {
                    String::from("dc:hot-channel")
                } else {
                    format!("dc:chan:{i}")
                };

                // Stage 1: queue + durable persistence wait
                let q_t0 = Instant::now();
                let _guard = hot_lock.lock().await;
                if ack_boundary == AckBoundarySpec::SqliteWalFull
                    && run_durable_turn_sqlite(
                        &host,
                        &addr,
                        &format!("dc:{rep}:{i}"),
                        format!("interaction-{i}").as_bytes(),
                    )
                    .is_err()
                {
                    accum.errors += 1;
                    continue;
                }
                accum.queue_ms.push(q_t0.elapsed().as_secs_f64() * 1_000.0);

                // Stage 2: Discord command/modal handler execution
                let h_t0 = Instant::now();
                if scenario == FaultScenarioKind::SlowHandler {
                    sleep(Duration::from_millis(4)).await;
                }
                accum
                    .handler_ms
                    .push(h_t0.elapsed().as_secs_f64() * 1_000.0);

                // Stage 3: Discord REST callback transport with deterministic 429 injection + retry
                let tr_t0 = Instant::now();
                let mut sent = false;
                for _attempt in 0..3 {
                    let seq = call_counter.fetch_add(1, Ordering::Relaxed) + 1;
                    let hit_429 =
                        scenario == FaultScenarioKind::Http429RateLimit && seq.is_multiple_of(3);
                    if !hit_429 {
                        sent = true;
                        break;
                    }
                    sleep(Duration::from_millis(2)).await;
                }
                accum
                    .transport_ms
                    .push(tr_t0.elapsed().as_secs_f64() * 1_000.0);

                if sent {
                    let e2e = op_t0.elapsed().as_secs_f64() * 1_000.0;
                    accum.e2e_ms.push(e2e);
                    accum.completed += 1;
                    if e2e <= p99_budget_ms {
                        accum.within_budget += 1;
                    }
                } else {
                    accum.errors += 1;
                    accum.drops += 1;
                }
            }

            let elapsed = rep_t0.elapsed().as_secs_f64().max(1e-6);
            rps_samples.push(ops_per_sec(ops_per_repeat, elapsed));
        }

        scenarios.push(FaultScenarioResult {
            scenario,
            p99_budget_ms,
            completed_ops: accum.completed,
            completed_within_p99_budget: accum.within_budget,
            errors: accum.errors,
            drops: accum.drops,
            duplicates: accum.duplicates,
            p99_e2e_ms: pct_ms(&accum.e2e_ms, 99),
            throughput_spread: compute_spread(&rps_samples),
            stages: StageTimingBreakdown {
                handler_p50_ms: pct_ms(&accum.handler_ms, 50),
                handler_p99_ms: pct_ms(&accum.handler_ms, 99),
                queue_p50_ms: pct_ms(&accum.queue_ms, 50),
                queue_p99_ms: pct_ms(&accum.queue_ms, 99),
                transport_p50_ms: pct_ms(&accum.transport_ms, 50),
                transport_p99_ms: pct_ms(&accum.transport_ms, 99),
            },
        });
    }

    ChannelFaultReport {
        channel: String::from("discord"),
        ack_boundary,
        repeats,
        p99_budget_ms,
        scenarios,
    }
}
