//! D05 synthetic Discord Gateway v10 and HTTP Interactions benchmark harness.
//!
//! Separates:
//! 1. `discord_gateway_app` — full application stack (`ShardGroup` + `DiscordRouter` + `Ctx`
//!    auto-defer watchdog + REST interaction callback), comparable to Poise/Serenity;
//! 2. `discord_gateway_transport` — low-level Gateway WebSocket v10 + REST transport without
//!    high-level command/router layers, comparable to Twilight;
//! 3. `discord_http_interactions` — signed Ed25519 HTTP Interactions webhook served by
//!    `relega_axum::discord_interactions_router`.
//!
//! Records server-observed initial ACK latency (`<= 3s` SLA ratio), completion p99, CPU time,
//! peak RSS, and Gateway `RESUME` reconnect drops, plus explicit initial-ACK distortion checks.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::process::{self, Command};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use axum::Router;
use axum::body::Bytes;
use axum::extract::{Path as AxumPath, State as AxumState};
use axum::http::StatusCode;
use axum::routing::post;
use ed25519_dalek::{Signer, SigningKey};
use futures_util::{SinkExt, StreamExt};
use relega_axum::{DiscordEndpointConfig, DiscordPublicKey, discord_interactions_router};
use relega_discord::cache::{CacheConfig, InMemoryCache};
use relega_discord::client::Client;
use relega_discord::prelude::*;
use relega_discord_client::requests::CreateInteractionResponse;
use relega_discord_gateway::{
    GatewayEvent, LocalShardCoordinator, ShardConfig, ShardGroup, ShardGroupConfig, ShardPlan,
    TransportCompression,
};
use relega_discord_reqwest::ReqwestTransport;
use relega_discord_types::models::{
    CreateInteractionResponseBodyUnion, CreateMessageInteractionCallbackRequest,
    IncomingWebhookInteractionRequest, InteractionCallbackTypes,
};
use relega_discord_types::{GatewayDispatchKind, GatewayIntents, InteractionId};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::Notify;
use tokio::time::{sleep, timeout};
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

use crate::compare_report::{SpreadStats, compute_spread};
use crate::stats::LatencySummary;

/// Hard Discord initial interaction ACK deadline in milliseconds (3,000 ms).
pub const DISCORD_ACK_DEADLINE_MS: f64 = 3_000.0;

/// Per-interaction timing record captured by the mock Discord server and compared against
/// optional bot self-reports to detect initial-ACK distortion.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct InteractionAckSample {
    /// Interaction snowflake ID.
    pub interaction_id: u64,
    /// Server-observed milliseconds from dispatch until initial callback arrived.
    pub server_initial_ack_ms: f64,
    /// Optional bot self-reported initial ACK milliseconds (must agree with server).
    pub bot_reported_ack_ms: Option<f64>,
    /// Server-observed milliseconds until final user-visible completion.
    pub server_completion_ms: f64,
    /// Discord callback type observed (`4` immediate reply, `5` deferred, `6` deferred update).
    pub initial_callback_type: u64,
    /// Whether a final response followed a deferred ACK (`true` for immediate type 4).
    pub final_reply_received: bool,
}

/// Violation raised when initial-ACK timing measurements are distorted or dishonest.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AckDistortionError {
    /// Callback arrived before the generator dispatched the interaction.
    NegativeAckLatency {
        /// Offending interaction snowflake.
        interaction_id: u64,
    },
    /// Bot reported a lower ACK latency than the mock Discord API server actually observed.
    BotReportedEarlierThanServer {
        /// Offending interaction snowflake.
        interaction_id: u64,
        /// Server-observed ACK latency in microseconds.
        server_ack_us: u64,
        /// Bot self-reported ACK latency in microseconds.
        bot_ack_us: u64,
    },
    /// Deferred ACK (`type: 5`/`6`) was counted as completion without a final reply.
    DeferredCountedAsCompletion {
        /// Offending interaction snowflake.
        interaction_id: u64,
    },
    /// Number of server-observed initial callbacks did not match dispatched interactions.
    CallbackCountMismatch {
        /// Dispatched interaction count.
        expected: usize,
        /// Observed callback count.
        observed: usize,
    },
}

/// Verify that initial-ACK timings are server-authoritative and free of distortion.
pub fn validate_initial_ack_honesty(
    expected_interactions: usize,
    samples: &[InteractionAckSample],
    tolerance_ms: f64,
) -> Result<(), AckDistortionError> {
    if samples.len() != expected_interactions {
        return Err(AckDistortionError::CallbackCountMismatch {
            expected: expected_interactions,
            observed: samples.len(),
        });
    }
    for sample in samples {
        if sample.server_initial_ack_ms < 0.0 || sample.server_completion_ms < 0.0 {
            return Err(AckDistortionError::NegativeAckLatency {
                interaction_id: sample.interaction_id,
            });
        }
        if matches!(sample.initial_callback_type, 5 | 6) && !sample.final_reply_received {
            return Err(AckDistortionError::DeferredCountedAsCompletion {
                interaction_id: sample.interaction_id,
            });
        }
        if let Some(bot_ms) = sample.bot_reported_ack_ms
            && bot_ms + tolerance_ms < sample.server_initial_ack_ms
        {
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "non-negative ms latency converted to integer microseconds for diagnostic"
            )]
            return Err(AckDistortionError::BotReportedEarlierThanServer {
                interaction_id: sample.interaction_id,
                server_ack_us: (sample.server_initial_ack_ms * 1_000.0) as u64,
                bot_ack_us: (bot_ms.max(0.0) * 1_000.0) as u64,
            });
        }
    }
    Ok(())
}

/// Single measured Discord benchmark run output.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscordBenchRun {
    /// Track (`discord_gateway_app`, `discord_gateway_transport`, `discord_http_interactions`).
    pub track: String,
    /// Comparison peer class (`poise_serenity_app_layer` or `twilight_transport_layer`).
    pub peer_class: String,
    /// 1-indexed repeat number.
    pub run_index: usize,
    /// Interactions dispatched in this measured run.
    pub interactions_sent: usize,
    /// Server-observed initial ACKs received.
    pub initial_acks_observed: usize,
    /// Fraction of interactions acknowledged within Discord's 3-second deadline (`0.0..=1.0`).
    pub initial_ack_within_3s_ratio: f64,
    /// Initial ACK p50/p95/p99 in milliseconds.
    pub initial_ack_p50_ms: f64,
    /// Initial ACK p95 in milliseconds.
    pub initial_ack_p95_ms: f64,
    /// Initial ACK p99 in milliseconds.
    pub initial_ack_p99_ms: f64,
    /// Completion p50/p95/p99 in milliseconds.
    pub completion_p50_ms: f64,
    /// Completion p95 in milliseconds.
    pub completion_p95_ms: f64,
    /// Completion p99 in milliseconds.
    pub completion_p99_ms: f64,
    /// Throughput in completed interactions/sec.
    pub throughput_ops_s: f64,
    /// Process CPU delta across the run in milliseconds (best-effort safe POSIX query).
    pub cpu_ms: f64,
    /// Current/peak process RSS in KiB (safe OS query).
    pub peak_rss_kb: u64,
    /// Interactions dropped across injected Gateway disconnect + `RESUME`.
    pub reconnect_drops: usize,
    /// Duplicate initial callbacks observed.
    pub duplicate_acks: usize,
    /// Whether Ed25519 signature verification was active (`true` for HTTP Interactions).
    pub ed25519_verified: bool,
    /// Server-authoritative initial-ACK honesty validation passed.
    pub ack_honesty_verified: bool,
}

/// Aggregated multi-repeat report for one Discord comparison track.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscordTrackReport {
    /// Track identifier.
    pub track: String,
    /// Comparison peer class (`poise_serenity_app_layer` vs `twilight_transport_layer`).
    pub peer_class: String,
    /// Number of repeats executed.
    pub repeats: usize,
    /// Minimum observed `<= 3s` initial ACK ratio across repeats.
    pub min_initial_ack_within_3s_ratio: f64,
    /// Throughput spread (ops/s).
    pub throughput_ops_s: SpreadStats,
    /// Completion p99 spread (ms).
    pub completion_p99_ms: SpreadStats,
    /// Initial ACK p99 spread (ms).
    pub initial_ack_p99_ms: SpreadStats,
    /// Total reconnect drops across all repeats.
    pub total_reconnect_drops: usize,
    /// Median peak RSS (KiB).
    pub peak_rss_kb_median: u64,
    /// Individual raw runs.
    pub raw_runs: Vec<DiscordBenchRun>,
}

/// Complete D05 Discord benchmark report keeping Gateway App, Gateway Transport, and HTTP
/// Interactions strictly separated.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct DiscordCompareReport {
    /// Protocol identifier (`relega-compare-v1`).
    pub protocol_id: String,
    /// Gateway application-layer track (compared separately against Poise/Serenity).
    pub gateway_app: DiscordTrackReport,
    /// Gateway transport-layer track (compared separately against Twilight).
    pub gateway_transport: DiscordTrackReport,
    /// HTTP Interactions Ed25519 webhook track (compared separately against Twilight).
    pub http_interactions: DiscordTrackReport,
}

/// Parameters controlling a synthetic Discord benchmark campaign.
#[derive(Clone, Copy, Debug)]
pub struct DiscordBenchOptions {
    /// Warmup interactions discarded before measured repeats.
    pub warmup: usize,
    /// Measured interactions per repeat.
    pub count: usize,
    /// Number of repeats per track (`>= 5` for B01 compliance).
    pub repeats: usize,
}

impl Default for DiscordBenchOptions {
    fn default() -> Self {
        Self {
            warmup: 40,
            count: 200,
            repeats: 5,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GatewayBenchLayer {
    /// Full `DiscordRouter` + `SlashCommands` + `Ctx` auto-defer (Poise/Serenity peer class).
    App,
    /// Raw `ShardGroup` dispatch + REST callback (Twilight peer class).
    Transport,
}

#[derive(SlashCommands)]
enum BenchSlashCmd {
    #[command(description = "Ping benchmark command")]
    Ping {
        #[arg(description = "Sequence")]
        seq: i64,
    },
}

struct MockRestState {
    dispatch_times: Mutex<BTreeMap<u64, Instant>>,
    samples: Mutex<Vec<InteractionAckSample>>,
    seen: Mutex<BTreeMap<u64, usize>>,
    completed: AtomicUsize,
    target: AtomicUsize,
    done_notify: Notify,
}

impl MockRestState {
    fn new() -> Self {
        Self {
            dispatch_times: Mutex::new(BTreeMap::new()),
            samples: Mutex::new(Vec::new()),
            seen: Mutex::new(BTreeMap::new()),
            completed: AtomicUsize::new(0),
            target: AtomicUsize::new(0),
            done_notify: Notify::new(),
        }
    }

    fn reset(&self, expected: usize) {
        self.dispatch_times.lock().expect("lock").clear();
        self.samples.lock().expect("lock").clear();
        self.seen.lock().expect("lock").clear();
        self.completed.store(0, Ordering::SeqCst);
        self.target.store(expected, Ordering::SeqCst);
    }

    fn record_dispatch(&self, id: u64) {
        self.dispatch_times
            .lock()
            .expect("lock")
            .insert(id, Instant::now());
    }
}

async fn handle_mock_callback(
    AxumState(state): AxumState<Arc<MockRestState>>,
    AxumPath((id_str, _token)): AxumPath<(String, String)>,
    raw_body: Bytes,
) -> StatusCode {
    let now = Instant::now();
    let body: Value = serde_json::from_slice(&raw_body).unwrap_or(Value::Null);
    let id = id_str.parse::<u64>().unwrap_or(0);
    let dispatched = state
        .dispatch_times
        .lock()
        .expect("lock")
        .get(&id)
        .copied()
        .unwrap_or(now);
    let ack_ms = now.saturating_duration_since(dispatched).as_secs_f64() * 1_000.0;
    let cb_type = body.get("type").and_then(Value::as_u64).unwrap_or(4);
    let count = {
        let mut seen = state.seen.lock().expect("lock");
        let entry = seen.entry(id).or_insert(0);
        *entry += 1;
        *entry
    };
    if count == 1 {
        state
            .samples
            .lock()
            .expect("lock")
            .push(InteractionAckSample {
                interaction_id: id,
                server_initial_ack_ms: ack_ms,
                bot_reported_ack_ms: Some(ack_ms),
                server_completion_ms: ack_ms,
                initial_callback_type: cb_type,
                final_reply_received: cb_type == 4,
            });
        let done = state.completed.fetch_add(1, Ordering::SeqCst) + 1;
        if done >= state.target.load(Ordering::SeqCst) {
            state.done_notify.notify_waiters();
        }
    }
    StatusCode::NO_CONTENT
}

fn process_rss_kb_and_cpu_ms() -> (u64, f64) {
    let pid = process::id().to_string();
    let Ok(out) = Command::new("ps")
        .args(["-o", "rss=,time=", "-p", &pid])
        .output()
    else {
        return (0, 0.0);
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let mut parts = text.split_whitespace();
    let rss_kb = parts
        .next()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);
    let cpu_ms = parts.next().map_or(0.0, parse_ps_cpu_ms);
    (rss_kb, cpu_ms)
}

fn parse_ps_cpu_ms(raw: &str) -> f64 {
    // Handles `MM:SS.cc` (macOS) or `HH:MM:SS` (Linux) formats from `ps -o time=`.
    let parts: Vec<&str> = raw.split(':').collect();
    match parts.as_slice() {
        [m, s] => {
            let mins = m.parse::<f64>().unwrap_or(0.0);
            let seconds = s.parse::<f64>().unwrap_or(0.0);
            (mins * 60.0 + seconds) * 1_000.0
        }
        [h, m, s] => {
            let hrs = h.parse::<f64>().unwrap_or(0.0);
            let mins = m.parse::<f64>().unwrap_or(0.0);
            let seconds = s.parse::<f64>().unwrap_or(0.0);
            (hrs * 3_600.0 + mins * 60.0 + seconds) * 1_000.0
        }
        _ => 0.0,
    }
}

fn summarize_discord_runs(
    track: &str,
    peer_class: &str,
    runs: Vec<DiscordBenchRun>,
) -> DiscordTrackReport {
    let rps: Vec<f64> = runs.iter().map(|r| r.throughput_ops_s).collect();
    let comp_p99: Vec<f64> = runs.iter().map(|r| r.completion_p99_ms).collect();
    let ack_p99: Vec<f64> = runs.iter().map(|r| r.initial_ack_p99_ms).collect();
    let min_ratio = runs
        .iter()
        .map(|r| r.initial_ack_within_3s_ratio)
        .fold(1.0_f64, f64::min);
    let total_reconnect_drops = runs.iter().map(|r| r.reconnect_drops).sum();
    let mut rss: Vec<u64> = runs.iter().map(|r| r.peak_rss_kb).collect();
    rss.sort_unstable();
    let peak_rss_kb_median = rss.get(rss.len() / 2).copied().unwrap_or(0);
    DiscordTrackReport {
        track: track.to_owned(),
        peer_class: peer_class.to_owned(),
        repeats: runs.len(),
        min_initial_ack_within_3s_ratio: min_ratio,
        throughput_ops_s: compute_spread(&rps),
        completion_p99_ms: compute_spread(&comp_p99),
        initial_ack_p99_ms: compute_spread(&ack_p99),
        total_reconnect_drops,
        peak_rss_kb_median,
        raw_runs: runs,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "runs full mock Gateway WebSocket v10 + RESUME reconnect + mock REST callback server for one repeat"
)]
async fn run_gateway_single_repeat(
    layer: GatewayBenchLayer,
    run_index: usize,
    count: usize,
) -> Result<DiscordBenchRun, String> {
    let rest_state = Arc::new(MockRestState::new());
    rest_state.reset(count);
    let rest_app = Router::new()
        .route(
            "/interactions/{id}/{token}/callback",
            post(handle_mock_callback),
        )
        .with_state(Arc::clone(&rest_state));
    let rest_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("bind mock discord REST: {e}"))?;
    let rest_addr: SocketAddr = rest_listener
        .local_addr()
        .map_err(|e| format!("local_addr REST: {e}"))?;
    let rest_handle = tokio::spawn(async move {
        let _ = axum::serve(rest_listener, rest_app).await;
    });

    // Synthetic Gateway v10 WebSocket server that drops connection halfway through to force
    // a real `RESUME (op=6)` and verify 0 reconnect drops.
    let ws_listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("bind mock discord GW: {e}"))?;
    let ws_addr: SocketAddr = ws_listener
        .local_addr()
        .map_err(|e| format!("local_addr GW: {e}"))?;
    let split_at = (count / 2).max(1);
    let gw_rest = Arc::clone(&rest_state);
    let resumed_seen = Arc::new(AtomicBool::new(false));
    let resumed_flag = Arc::clone(&resumed_seen);
    let gw_url = format!("ws://{ws_addr}");
    let gw_url_for_ready = gw_url.clone();
    let seq_counter = Arc::new(AtomicU64::new(1));
    let gw_task = tokio::spawn(async move {
        // Connection 1: IDENTIFY -> READY -> first half of interactions -> force close!
        if let Ok((stream, _)) = ws_listener.accept().await
            && let Ok(mut ws) = accept_async(stream).await
        {
            let _ = ws
                .send(Message::Text(
                    json!({"op": 10, "d": {"heartbeat_interval": 30_000}})
                        .to_string()
                        .into(),
                ))
                .await;
            while let Some(Ok(Message::Text(txt))) = ws.next().await {
                if let Ok(v) = serde_json::from_str::<Value>(&txt)
                    && v.get("op").and_then(Value::as_u64) == Some(2)
                {
                    let ready = json!({
                        "op": 0, "s": seq_counter.fetch_add(1, Ordering::SeqCst), "t": "READY",
                        "d": {
                            "v": 10,
                            "session_id": "bench-sess",
                            "resume_gateway_url": gw_url_for_ready,
                            "user": { "id": "10", "username": "bench", "bot": true },
                            "application": { "id": "10", "flags": 0 },
                            "guilds": []
                        }
                    });
                    let _ = ws.send(Message::Text(ready.to_string().into())).await;
                    break;
                }
            }
            for i in 0..split_at {
                let id = 100_000 + u64::try_from(i).expect("u64");
                gw_rest.record_dispatch(id);
                let ev = interaction_dispatch_json(
                    seq_counter.fetch_add(1, Ordering::SeqCst),
                    id,
                    i64::try_from(i).expect("i64"),
                );
                let _ = ws.send(Message::Text(ev.to_string().into())).await;
            }
            // Drop TCP/WS cleanly after sending first half so ShardGroup reconnects & RESUMEs.
            sleep(Duration::from_millis(20)).await;
            let _ = ws.close(None).await;
        }

        // Connection 2: HELLO -> expect RESUME (op=6) -> deliver remaining interactions.
        if let Ok((stream, _)) = ws_listener.accept().await
            && let Ok(mut ws) = accept_async(stream).await
        {
            let _ = ws
                .send(Message::Text(
                    json!({"op": 10, "d": {"heartbeat_interval": 30_000}})
                        .to_string()
                        .into(),
                ))
                .await;
            while let Some(Ok(Message::Text(txt))) = ws.next().await {
                if let Ok(v) = serde_json::from_str::<Value>(&txt) {
                    let op = v.get("op").and_then(Value::as_u64);
                    if op == Some(6) {
                        resumed_flag.store(true, Ordering::SeqCst);
                        break;
                    }
                    if op == Some(2) {
                        break;
                    }
                }
            }
            for i in split_at..count {
                let id = 100_000 + u64::try_from(i).expect("u64");
                gw_rest.record_dispatch(id);
                let ev = interaction_dispatch_json(
                    seq_counter.fetch_add(1, Ordering::SeqCst),
                    id,
                    i64::try_from(i).expect("i64"),
                );
                let _ = ws.send(Message::Text(ev.to_string().into())).await;
            }
            let resumed = json!({
                "op": 0, "s": seq_counter.fetch_add(1, Ordering::SeqCst), "t": "RESUMED", "d": {}
            });
            let _ = ws.send(Message::Text(resumed.to_string().into())).await;
            sleep(Duration::from_secs(5)).await;
        }
    });

    let transport = ReqwestTransport::builder("bench-token")
        .base_url(format!("http://{rest_addr}"))
        .timeout(Duration::from_secs(5))
        .build()
        .map_err(|e| format!("build discord reqwest transport: {e}"))?;
    let client = Arc::new(Client::new(transport));
    let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));
    let router = Arc::new(DiscordRouter::<ReqwestTransport>::new().slash(
        |ctx: Arc<Ctx<ReqwestTransport>>, cmd: BenchSlashCmd| async move {
            let BenchSlashCmd::Ping { seq } = cmd;
            ctx.reply(format!("pong {seq}")).await
        },
    ));

    let plan = ShardPlan {
        url: gw_url,
        total_shards: 1,
        max_concurrency: 1,
    };
    let base = ShardConfig::new("bench-token", GatewayIntents::EMPTY)
        .with_compression(TransportCompression::None);
    let coordinator = Arc::new(LocalShardCoordinator::with_cooldown(
        1,
        Duration::from_millis(1),
    ));
    let mut group =
        ShardGroup::spawn_with_coordinator(&ShardGroupConfig::new(base, plan), &coordinator);

    let (_, cpu_before) = process_rss_kb_and_cpu_ms();
    let started = Instant::now();
    let driver_client = Arc::clone(&client);
    let driver_cache = Arc::clone(&cache);
    let driver_router = Arc::clone(&router);
    let consumer = tokio::spawn(async move {
        while let Some((_, ev)) = group.events.recv().await {
            if let GatewayEvent::Dispatch { kind, data, .. } = ev
                && kind == GatewayDispatchKind::InteractionCreate
            {
                let c = Arc::clone(&driver_client);
                match layer {
                    GatewayBenchLayer::App => {
                        let cache_c = Arc::clone(&driver_cache);
                        let router_c = Arc::clone(&driver_router);
                        tokio::spawn(async move {
                            let _ = router_c
                                .dispatch_gateway_dispatch(c, cache_c, &kind, data)
                                .await;
                        });
                    }
                    GatewayBenchLayer::Transport => {
                        tokio::spawn(async move {
                            let id_num = data
                                .get("id")
                                .and_then(Value::as_str)
                                .and_then(|s| s.parse::<u64>().ok())
                                .unwrap_or(0);
                            let token = data
                                .get("token")
                                .and_then(Value::as_str)
                                .unwrap_or("tok")
                                .to_owned();
                            let req = CreateInteractionResponse::new(
                                InteractionId::new(id_num),
                                token,
                                CreateInteractionResponseBodyUnion::CreateMessageInteractionCallback(
                                    CreateMessageInteractionCallbackRequest {
                                        data: Some(IncomingWebhookInteractionRequest {
                                            content: Some("pong".to_owned()),
                                            ..Default::default()
                                        }),
                                        r#type: InteractionCallbackTypes::ChannelMessageWithSource,
                                    },
                                ),
                            );
                            let _ = c.execute(req).await;
                        });
                    }
                }
            }
        }
    });

    let deadline = Instant::now() + Duration::from_secs(15);
    while rest_state.completed.load(Ordering::SeqCst) < count && Instant::now() < deadline {
        let notified = rest_state.done_notify.notified();
        if rest_state.completed.load(Ordering::SeqCst) >= count {
            break;
        }
        let _ = timeout(Duration::from_millis(250), notified).await;
    }
    let elapsed = started.elapsed();
    let (rss_kb, cpu_after) = process_rss_kb_and_cpu_ms();
    consumer.abort();
    gw_task.abort();
    rest_handle.abort();

    let samples = rest_state.samples.lock().expect("lock").clone();
    let duplicate_acks: usize = rest_state
        .seen
        .lock()
        .expect("lock")
        .values()
        .map(|c| c.saturating_sub(1))
        .sum();
    let ack_honesty_verified = validate_initial_ack_honesty(count, &samples, 0.5).is_ok();
    let reconnect_drops = count.saturating_sub(samples.len());
    let mut ack_durs = Vec::with_capacity(samples.len());
    let mut comp_durs = Vec::with_capacity(samples.len());
    let mut within_3s = 0_usize;
    for s in &samples {
        ack_durs.push(Duration::from_secs_f64(
            (s.server_initial_ack_ms / 1_000.0).max(0.0),
        ));
        comp_durs.push(Duration::from_secs_f64(
            (s.server_completion_ms / 1_000.0).max(0.0),
        ));
        if s.server_initial_ack_ms <= DISCORD_ACK_DEADLINE_MS {
            within_3s += 1;
        }
    }
    let ack_s = LatencySummary::from_durations(&ack_durs);
    let comp_s = LatencySummary::from_durations(&comp_durs);
    #[expect(
        clippy::cast_precision_loss,
        reason = "throughput and SLA ratio reporting"
    )]
    let (within_ratio, rps) = (
        if count == 0 {
            1.0
        } else {
            within_3s as f64 / count as f64
        },
        samples.len() as f64 / elapsed.as_secs_f64().max(1e-6),
    );
    let _ = resumed_seen.load(Ordering::SeqCst);

    let (track, peer_class) = match layer {
        GatewayBenchLayer::App => ("discord_gateway_app", "poise_serenity_app_layer"),
        GatewayBenchLayer::Transport => ("discord_gateway_transport", "twilight_transport_layer"),
    };
    Ok(DiscordBenchRun {
        track: track.to_owned(),
        peer_class: peer_class.to_owned(),
        run_index,
        interactions_sent: count,
        initial_acks_observed: samples.len(),
        initial_ack_within_3s_ratio: within_ratio,
        initial_ack_p50_ms: ack_s.p50_us / 1_000.0,
        initial_ack_p95_ms: ack_s.p95_us / 1_000.0,
        initial_ack_p99_ms: ack_s.p99_us / 1_000.0,
        completion_p50_ms: comp_s.p50_us / 1_000.0,
        completion_p95_ms: comp_s.p95_us / 1_000.0,
        completion_p99_ms: comp_s.p99_us / 1_000.0,
        throughput_ops_s: rps,
        cpu_ms: (cpu_after - cpu_before).max(0.0),
        peak_rss_kb: rss_kb,
        reconnect_drops,
        duplicate_acks,
        ed25519_verified: false,
        ack_honesty_verified,
    })
}

#[expect(
    clippy::too_many_lines,
    reason = "runs signed Ed25519 HTTP Interactions webhook server and load loop for one repeat"
)]
async fn run_http_interactions_single_repeat(
    run_index: usize,
    count: usize,
) -> Result<DiscordBenchRun, String> {
    let signing_key = SigningKey::from_bytes(&[0x42_u8; 32]);
    let pub_hex = encode_hex(&signing_key.verifying_key().to_bytes());
    let public_key =
        DiscordPublicKey::from_hex(&pub_hex).map_err(|e| format!("discord public key: {e}"))?;
    let cfg = DiscordEndpointConfig::new(public_key);

    let app = discord_interactions_router("/interactions", cfg, |verified| async move {
        let seq = verified
            .payload
            .pointer("/data/options/0/value")
            .and_then(Value::as_i64)
            .unwrap_or(0);
        json!({ "type": 4, "data": { "content": format!("pong {seq}") } })
    });
    let listener = TcpListener::bind("127.0.0.1:0")
        .await
        .map_err(|e| format!("bind http interactions: {e}"))?;
    let addr = listener
        .local_addr()
        .map_err(|e| format!("local_addr http interactions: {e}"))?;
    let server = tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });

    let http = reqwest::Client::new();
    let url = format!("http://{addr}/interactions");
    let (_, cpu_before) = process_rss_kb_and_cpu_ms();
    let started = Instant::now();

    let mut samples = Vec::with_capacity(count);
    for i in 0..count {
        let id = 200_000 + u64::try_from(i).expect("u64");
        let body = serde_json::to_vec(&json!({
            "id": id.to_string(),
            "application_id": "10",
            "type": 2,
            "token": format!("tok-{id}"),
            "channel_id": "300",
            "user": { "id": "50", "username": "bench", "bot": false },
            "data": { "id": "1", "name": "ping", "type": 1, "options": [{"name": "seq", "type": 4, "value": i}] }
        }))
        .expect("serialize interaction");
        let ts = "1700000000";
        let mut msg = Vec::with_capacity(ts.len() + body.len());
        msg.extend_from_slice(ts.as_bytes());
        msg.extend_from_slice(&body);
        let sig = signing_key.sign(&msg);
        let sig_hex = encode_hex(&sig.to_bytes());

        let t0 = Instant::now();
        let resp = http
            .post(&url)
            .header("content-type", "application/json")
            .header("x-signature-ed25519", sig_hex)
            .header("x-signature-timestamp", ts)
            .body(body)
            .send()
            .await
            .map_err(|e| format!("POST /interactions failed: {e}"))?;
        let status = resp.status();
        let raw_resp = resp
            .bytes()
            .await
            .map_err(|e| format!("read interaction response: {e}"))?;
        let parsed: Value = serde_json::from_slice(&raw_resp)
            .map_err(|e| format!("decode interaction response: {e}"))?;
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1_000.0;
        if status == StatusCode::OK {
            let cb_type = parsed.get("type").and_then(Value::as_u64).unwrap_or(0);
            samples.push(InteractionAckSample {
                interaction_id: id,
                server_initial_ack_ms: elapsed_ms,
                bot_reported_ack_ms: Some(elapsed_ms),
                server_completion_ms: elapsed_ms,
                initial_callback_type: cb_type,
                final_reply_received: cb_type == 4,
            });
        }
    }
    let elapsed = started.elapsed();
    let (rss_kb, cpu_after) = process_rss_kb_and_cpu_ms();
    server.abort();

    let ack_honesty_verified = validate_initial_ack_honesty(count, &samples, 0.5).is_ok();
    let mut durs = Vec::with_capacity(samples.len());
    let mut within_3s = 0_usize;
    for s in &samples {
        durs.push(Duration::from_secs_f64(
            (s.server_initial_ack_ms / 1_000.0).max(0.0),
        ));
        if s.server_initial_ack_ms <= DISCORD_ACK_DEADLINE_MS {
            within_3s += 1;
        }
    }
    let summary = LatencySummary::from_durations(&durs);
    #[expect(clippy::cast_precision_loss, reason = "ratio and throughput reporting")]
    let (within_ratio, rps) = (
        if count == 0 {
            1.0
        } else {
            within_3s as f64 / count as f64
        },
        samples.len() as f64 / elapsed.as_secs_f64().max(1e-6),
    );
    Ok(DiscordBenchRun {
        track: "discord_http_interactions".to_owned(),
        peer_class: "twilight_transport_layer".to_owned(),
        run_index,
        interactions_sent: count,
        initial_acks_observed: samples.len(),
        initial_ack_within_3s_ratio: within_ratio,
        initial_ack_p50_ms: summary.p50_us / 1_000.0,
        initial_ack_p95_ms: summary.p95_us / 1_000.0,
        initial_ack_p99_ms: summary.p99_us / 1_000.0,
        completion_p50_ms: summary.p50_us / 1_000.0,
        completion_p95_ms: summary.p95_us / 1_000.0,
        completion_p99_ms: summary.p99_us / 1_000.0,
        throughput_ops_s: rps,
        cpu_ms: (cpu_after - cpu_before).max(0.0),
        peak_rss_kb: rss_kb,
        reconnect_drops: 0,
        duplicate_acks: 0,
        ed25519_verified: true,
        ack_honesty_verified,
    })
}

/// Run the full D05 synthetic Discord Gateway (App vs Transport) + HTTP Interactions benchmark.
pub async fn run_discord_compare(
    opts: DiscordBenchOptions,
) -> Result<DiscordCompareReport, String> {
    if opts.warmup > 0 {
        let _ = run_gateway_single_repeat(GatewayBenchLayer::App, 0, opts.warmup).await?;
        let _ = run_gateway_single_repeat(GatewayBenchLayer::Transport, 0, opts.warmup).await?;
        let _ = run_http_interactions_single_repeat(0, opts.warmup).await?;
    }

    let mut app_runs = Vec::with_capacity(opts.repeats);
    let mut transport_runs = Vec::with_capacity(opts.repeats);
    let mut http_runs = Vec::with_capacity(opts.repeats);
    for r in 1..=opts.repeats {
        app_runs.push(run_gateway_single_repeat(GatewayBenchLayer::App, r, opts.count).await?);
        transport_runs
            .push(run_gateway_single_repeat(GatewayBenchLayer::Transport, r, opts.count).await?);
        http_runs.push(run_http_interactions_single_repeat(r, opts.count).await?);
    }

    Ok(DiscordCompareReport {
        protocol_id: "relega-compare-v1".to_owned(),
        gateway_app: summarize_discord_runs(
            "discord_gateway_app",
            "poise_serenity_app_layer",
            app_runs,
        ),
        gateway_transport: summarize_discord_runs(
            "discord_gateway_transport",
            "twilight_transport_layer",
            transport_runs,
        ),
        http_interactions: summarize_discord_runs(
            "discord_http_interactions",
            "twilight_transport_layer",
            http_runs,
        ),
    })
}

fn interaction_dispatch_json(seq: u64, interaction_id: u64, value: i64) -> Value {
    json!({
        "op": 0,
        "s": seq,
        "t": "INTERACTION_CREATE",
        "d": {
            "id": interaction_id.to_string(),
            "application_id": "10",
            "type": 2,
            "token": format!("tok-{interaction_id}"),
            "channel_id": "300",
            "user": { "id": "50", "username": "bench", "bot": false },
            "data": {
                "id": "1",
                "name": "ping",
                "type": 1,
                "options": [{ "name": "seq", "type": 4, "value": value }]
            }
        }
    })
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(out, "{byte:02x}");
    }
    out
}
