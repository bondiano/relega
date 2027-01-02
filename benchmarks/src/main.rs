//! CLI runner for Relega internal microbenchmarks (`I1..I10`), end-to-end Telegram bot
//! scenarios (`S1..S6`), and the standalone local mock Bot API server for third-party
//! framework comparisons (`teloxide`, `telers`, `paperplane-tg`, `aiogram`, `grammY`, etc.).

use std::error::Error;
use std::fs;
use std::io;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use clap::{Parser, Subcommand, ValueEnum};
use relega_bench::compare_report::{MIN_PROTOCOL_REPEATS, aggregate_directory};
use relega_bench::discord_bench::{DiscordBenchOptions, run_discord_compare};
use relega_bench::fixtures::{callback_update_json, text_update_json};
use relega_bench::internal::run_internal_suite;
use relega_bench::mock_api::{MockApiConfig, MockBotApiServer, NetworkProfile, TrafficClass};
use relega_bench::scenarios::{ScenarioOptions, ScenarioSelect, TransportMode, run_scenarios};
use relega_bench::stats::{
    InternalBenchRow, ScenarioReport, format_internal_markdown, format_scenarios_markdown,
};
use serde::Serialize;
use serde_json::Value;
use tokio::signal::ctrl_c;

#[derive(Debug, Parser)]
#[command(
    name = "relega-bench",
    about = "Local mock Telegram Bot API, internal microbenchmarks, and bot comparison harness"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Run internal Relega subsystem microbenchmarks (I1..I10)
    Internal {
        /// Optional substring filter (e.g. "I1", "codec", "registry", "sqlite", "crc32")
        #[arg(long)]
        filter: Option<String>,
        /// Run reduced iteration counts for a fast check
        #[arg(long)]
        quick: bool,
        /// Optional path to write structured JSON results
        #[arg(long)]
        json: Option<PathBuf>,
    },
    /// Run end-to-end Relega Telegram bot scenarios (S1..S6) against local mock Bot API
    Scenarios {
        /// Which scenario subset to run
        #[arg(long, value_enum, default_value_t = CliScenario::All)]
        scenario: CliScenario,
        /// Delivery transport for S1
        #[arg(long, value_enum, default_value_t = CliTransport::Both)]
        transport: CliTransport,
        /// Simulated Bot API network/fault profile
        #[arg(long, value_enum, default_value_t = CliProfile::Zero)]
        profile: CliProfile,
        /// Run reduced volumes for a fast check
        #[arg(long)]
        quick: bool,
        /// Optional path to write structured JSON results
        #[arg(long)]
        json: Option<PathBuf>,
    },
    /// Run both internal microbenchmarks and end-to-end scenarios
    All {
        /// Simulated Bot API network/fault profile for scenarios
        #[arg(long, value_enum, default_value_t = CliProfile::Zero)]
        profile: CliProfile,
        /// Run reduced volumes for a fast check
        #[arg(long)]
        quick: bool,
        /// Optional path to write structured JSON results
        #[arg(long)]
        json: Option<PathBuf>,
    },
    /// Start standalone local mock Bot API server for comparing external Telegram bots
    Mock {
        /// Loopback listen address for the mock Bot API (e.g. 127.0.0.1:8081)
        #[arg(long, default_value = "127.0.0.1:8081")]
        listen: SocketAddr,
        /// Expected bot token (used unless `--accept-any-token` is set)
        #[arg(long, default_value = "123456:relega_bench_token")]
        token: String,
        /// Accept requests for any `/bot<token>/<method>` path
        #[arg(long)]
        accept_any_token: bool,
        /// Simulated Bot API network/fault profile
        #[arg(long, value_enum, default_value_t = CliProfile::Zero)]
        profile: CliProfile,
        /// Operation mode: passive server, webhook open-loop push, or polling load injection
        #[arg(long, value_enum, default_value_t = MockMode::Serve)]
        mode: MockMode,
        /// External bot webhook URL (required when `--mode webhook-load`)
        #[arg(long)]
        webhook_url: Option<String>,
        /// Optional `X-Telegram-Bot-Api-Secret-Token` header sent on webhook pushes
        #[arg(long)]
        secret: Option<String>,
        /// Number of updates to inject in `webhook-load` or `polling-load` mode
        #[arg(long, default_value_t = 1_000)]
        count: usize,
        /// Number of distinct chat IDs distributed across injected updates
        #[arg(long, default_value_t = 200)]
        chats: i64,
        /// Open-loop arrival rate in updates/s (0 = unpaced max rate)
        #[arg(long, default_value_t = 0.0)]
        rate: f64,
        /// Maximum concurrent HTTP webhook connections (Telegram defaults to 40)
        #[arg(long, default_value_t = 40)]
        max_connections: usize,
        /// Timeout in seconds waiting for correlated replies after injection
        #[arg(long, default_value_t = 30)]
        wait_secs: u64,
        /// Optional path to write structured JSON stats
        #[arg(long)]
        json: Option<PathBuf>,
    },
    /// Aggregate and validate raw comparative benchmark `*.run.json` files under B01 rules
    Aggregate {
        /// Directory containing raw `*.run.json` sample files
        #[arg(long)]
        input: PathBuf,
        /// Minimum valid repeats required per ranked group
        #[arg(long, default_value_t = MIN_PROTOCOL_REPEATS)]
        min_repeats: usize,
        /// Optional path to write aggregated JSON summary
        #[arg(long)]
        json: Option<PathBuf>,
    },
    /// Run synthetic Discord Gateway (app & transport separately) and Ed25519 HTTP Interactions benchmarks (D05)
    DiscordBench {
        /// Discarded warmup interactions per track
        #[arg(long, default_value_t = 40)]
        warmup: usize,
        /// Measured interactions per repeat
        #[arg(long, default_value_t = 200)]
        count: usize,
        /// Number of repeats per track (`>= 5` for B01 compliance)
        #[arg(long, default_value_t = 5)]
        repeats: usize,
        /// Optional path to write structured JSON report
        #[arg(long)]
        json: Option<PathBuf>,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliScenario {
    All,
    S1,
    S2,
    S3,
    S4,
    S5,
    S6,
}

impl From<CliScenario> for ScenarioSelect {
    fn from(value: CliScenario) -> Self {
        match value {
            CliScenario::All => Self::All,
            CliScenario::S1 => Self::S1,
            CliScenario::S2 => Self::S2,
            CliScenario::S3 => Self::S3,
            CliScenario::S4 => Self::S4,
            CliScenario::S5 => Self::S5,
            CliScenario::S6 => Self::S6,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliTransport {
    Webhook,
    Polling,
    Both,
}

impl From<CliTransport> for TransportMode {
    fn from(value: CliTransport) -> Self {
        match value {
            CliTransport::Webhook => Self::Webhook,
            CliTransport::Polling => Self::Polling,
            CliTransport::Both => Self::Both,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliProfile {
    Zero,
    Wan,
}

impl From<CliProfile> for NetworkProfile {
    fn from(value: CliProfile) -> Self {
        match value {
            CliProfile::Zero => Self::ZeroLatency,
            CliProfile::Wan => Self::fast_wan(),
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum MockMode {
    Serve,
    WebhookLoad,
    PollingLoad,
}

#[derive(Serialize)]
struct CombinedReport {
    internal: Vec<InternalBenchRow>,
    scenarios: Vec<ScenarioReport>,
}

#[tokio::main]
#[expect(
    clippy::too_many_lines,
    reason = "top-level CLI subcommand dispatcher for internal, scenarios, mock, aggregate, and discord-bench"
)]
async fn main() -> Result<(), Box<dyn Error>> {
    let cli = Cli::parse();
    match cli.command {
        Command::Internal {
            filter,
            quick,
            json,
        } => {
            let rows = run_internal_suite(quick, filter.as_deref()).await;
            println!("=== Relega Internal Microbenchmarks (I1..I10) ===\n");
            println!("{}", format_internal_markdown(&rows));
            if let Some(path) = json {
                write_json(&path, &rows)?;
            }
        }
        Command::Scenarios {
            scenario,
            transport,
            profile,
            quick,
            json,
        } => {
            let reports = run_scenarios(ScenarioOptions {
                select: scenario.into(),
                transport: transport.into(),
                profile: profile.into(),
                quick,
            })
            .await;
            println!("=== Relega End-to-End Bot Scenarios (S1..S6) ===\n");
            println!("{}", format_scenarios_markdown(&reports));
            if let Some(path) = json {
                write_json(&path, &reports)?;
            }
        }
        Command::All {
            profile,
            quick,
            json,
        } => {
            let rows = run_internal_suite(quick, None).await;
            println!("=== Relega Internal Microbenchmarks (I1..I10) ===\n");
            println!("{}", format_internal_markdown(&rows));
            let reports = run_scenarios(ScenarioOptions {
                select: ScenarioSelect::All,
                transport: TransportMode::Both,
                profile: profile.into(),
                quick,
            })
            .await;
            println!("=== Relega End-to-End Bot Scenarios (S1..S6) ===\n");
            println!("{}", format_scenarios_markdown(&reports));
            if let Some(path) = json {
                write_json(
                    &path,
                    &CombinedReport {
                        internal: rows,
                        scenarios: reports,
                    },
                )?;
            }
        }
        Command::Mock {
            listen,
            token,
            accept_any_token,
            profile,
            mode,
            webhook_url,
            secret,
            count,
            chats,
            rate,
            max_connections,
            wait_secs,
            json,
        } => {
            run_mock_cli(MockCliArgs {
                listen,
                token,
                accept_any_token,
                profile: profile.into(),
                mode,
                webhook_url,
                secret,
                count,
                chats,
                rate,
                max_connections,
                wait_secs,
                json,
            })
            .await?;
        }
        Command::Aggregate {
            input,
            min_repeats,
            json,
        } => {
            let report = aggregate_directory(&input, min_repeats).map_err(io::Error::other)?;
            println!(
                "B01 aggregation complete: {} ranked track buckets, {} disqualified entries",
                report.ranked_tracks.len(),
                report.disqualified.len()
            );
            if let Some(path) = json {
                write_json(&path, &report)?;
            } else {
                println!("{}", serde_json::to_string_pretty(&report)?);
            }
        }
        Command::DiscordBench {
            warmup,
            count,
            repeats,
            json,
        } => {
            let report = run_discord_compare(DiscordBenchOptions {
                warmup,
                count,
                repeats,
            })
            .await
            .map_err(io::Error::other)?;
            println!(
                "D05 Discord benchmark complete:\n  \
                 Gateway App (vs Poise/Serenity):   median={:.1} ops/s, p99={:.2} ms, <=3s={:.1}%, reconnect_drops={}\n  \
                 Gateway Transport (vs Twilight):   median={:.1} ops/s, p99={:.2} ms, <=3s={:.1}%, reconnect_drops={}\n  \
                 HTTP Interactions (Ed25519):       median={:.1} ops/s, p99={:.2} ms, <=3s={:.1}%",
                report.gateway_app.throughput_ops_s.median,
                report.gateway_app.completion_p99_ms.median,
                report.gateway_app.min_initial_ack_within_3s_ratio * 100.0,
                report.gateway_app.total_reconnect_drops,
                report.gateway_transport.throughput_ops_s.median,
                report.gateway_transport.completion_p99_ms.median,
                report.gateway_transport.min_initial_ack_within_3s_ratio * 100.0,
                report.gateway_transport.total_reconnect_drops,
                report.http_interactions.throughput_ops_s.median,
                report.http_interactions.completion_p99_ms.median,
                report.http_interactions.min_initial_ack_within_3s_ratio * 100.0,
            );
            if let Some(path) = json {
                write_json(&path, &report)?;
            }
        }
    }
    Ok(())
}

struct MockCliArgs {
    listen: SocketAddr,
    token: String,
    accept_any_token: bool,
    profile: NetworkProfile,
    mode: MockMode,
    webhook_url: Option<String>,
    secret: Option<String>,
    count: usize,
    chats: i64,
    rate: f64,
    max_connections: usize,
    wait_secs: u64,
    json: Option<PathBuf>,
}

async fn run_mock_cli(args: MockCliArgs) -> Result<(), Box<dyn Error>> {
    let mock = MockBotApiServer::start(MockApiConfig {
        bind_addr: args.listen,
        bot_token: args.token,
        accept_any_token: args.accept_any_token,
        profile: args.profile,
        ..MockApiConfig::default()
    })
    .await?;

    println!(
        "Mock Telegram Bot API listening on {} (stats: {}/_bench/stats)",
        mock.base_url(),
        mock.base_url()
    );

    match args.mode {
        MockMode::Serve => {
            println!(
                "Mode: passive server. Point your bot base URL to {} and press Ctrl+C to print stats.",
                mock.base_url()
            );
            ctrl_c().await?;
        }
        MockMode::WebhookLoad => {
            let Some(target) = args.webhook_url else {
                return Err("--webhook-url is required in webhook-load mode".into());
            };
            let driver = mock.webhook_driver(target, args.secret, args.max_connections)?;
            let updates = build_external_mix(args.count, args.chats);
            let started = Instant::now();
            driver.push_open_loop(updates, args.rate).await;
            let reached = mock
                .wait_for_replies(
                    u64::try_from(args.count).expect("u64"),
                    Duration::from_secs(args.wait_secs),
                )
                .await;
            let elapsed = started.elapsed();
            let stats = mock.stats();
            #[expect(clippy::cast_precision_loss, reason = "CLI throughput display")]
            let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);
            println!(
                "Webhook load done (complete={reached}): {}/{} replies in {:.2} s ({:.0} rps), E2E p50/p95/p99={}, HTTP ack p50/p95/p99={}",
                stats.replies_correlated,
                args.count,
                elapsed.as_secs_f64(),
                rps,
                stats.healthy_e2e.format_p50_p95_p99(),
                stats.webhook_http.format_p50_p95_p99(),
            );
        }
        MockMode::PollingLoad => {
            println!("Waiting for bot to start calling getUpdates...");
            let connected = mock
                .wait_for_method_calls("getUpdates", 1, Duration::from_secs(60))
                .await;
            if !connected {
                return Err("timed out waiting for external bot to call getUpdates".into());
            }
            let updates = build_external_mix(args.count, args.chats);
            let started = Instant::now();
            mock.enqueue_polling_batch(updates);
            let reached = mock
                .wait_for_replies(
                    u64::try_from(args.count).expect("u64"),
                    Duration::from_secs(args.wait_secs),
                )
                .await;
            let elapsed = started.elapsed();
            let stats = mock.stats();
            #[expect(clippy::cast_precision_loss, reason = "CLI throughput display")]
            let rps = (stats.replies_correlated as f64) / elapsed.as_secs_f64().max(1e-6);
            println!(
                "Polling load done (complete={reached}): {}/{} replies in {:.2} s ({:.0} rps), E2E p50/p95/p99={}, max_offset={}",
                stats.replies_correlated,
                args.count,
                elapsed.as_secs_f64(),
                rps,
                stats.healthy_e2e.format_p50_p95_p99(),
                stats.max_acked_offset,
            );
        }
    }

    let stats = mock.stats();
    if let Some(path) = args.json {
        write_json(&path, &stats)?;
    } else if matches!(args.mode, MockMode::Serve) {
        println!("{}", serde_json::to_string_pretty(&stats)?);
    }
    mock.shutdown().await;
    Ok(())
}

fn build_external_mix(count: usize, chats: i64) -> Vec<(Value, TrafficClass)> {
    let num_chats = chats.max(1);
    (0..count)
        .map(|i| {
            let uid = i64::try_from(i + 1).expect("i64");
            let chat_id = (uid % num_chats) + 1;
            let payload = if i % 10 < 7 {
                text_update_json(uid, chat_id, chat_id, "private", &format!("/ping {i}"))
            } else {
                callback_update_json(
                    uid,
                    chat_id,
                    chat_id,
                    "private",
                    &format!("cb_{uid}"),
                    &format!("act:{i}"),
                )
            };
            (payload, TrafficClass::Healthy)
        })
        .collect()
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), Box<dyn Error>> {
    let body = serde_json::to_string_pretty(value)?;
    fs::write(path, body)?;
    println!("Wrote JSON report to {}", path.display());
    Ok(())
}
