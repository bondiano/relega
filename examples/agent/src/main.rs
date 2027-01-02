//! Runnable showcase binary hosting Relega's full 4-wave platform:
//! - Web Chat + CALM + Durable `ReAct` Agent + HITL (`AGENT_BIND_ADDR`, default `127.0.0.1:8090`)
//! - Bidirectional Streamable HTTP MCP server at `/mcp`
//! - `relega-inspect` admin server (`INSPECT_BIND_ADDR`, default `127.0.0.1:9091`) with
//!   `7:Agents` and `8:Channels` ready for `relega-observer`
//! - Optional live OpenAI/Ollama (`OPENAI_API_KEY` / `OPENAI_BASE_URL`), OTLP (`OTEL_EXPORTER_OTLP_ENDPOINT`),
//!   Telegram (`TELEGRAM_BOT_TOKEN`), and Discord (`DISCORD_BOT_TOKEN`)

use std::env;
use std::error::Error;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::serve;
use relega_agent::OpenAiCompatProvider;
use relega_agent_example::{ExampleLlmProvider, build_agent_platform, build_http_router};
use relega_inspect::run_drain_http;
use relega_otel::{OtelConfig, init_otel_layer};
use tokio::net::TcpListener;
use tokio::signal;
use tracing::{info, warn};
use tracing_subscriber::fmt;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::registry;
use tracing_subscriber::util::SubscriberInitExt as _;

fn env_opt(name: &str) -> Option<String> {
    env::var(name)
        .ok()
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {
    let args: Vec<String> = env::args().collect();
    if args.iter().any(|a| a == "--drain") {
        let mut addr = env_opt("RELEGA_INSPECT_ADDR")
            .or_else(|| env_opt("INSPECT_BIND_ADDR"))
            .unwrap_or_else(|| String::from("127.0.0.1:9091"));
        let mut grace_secs = env_opt("RELEGA_DRAIN_GRACE_SECS")
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(0);
        let mut idx = 1_usize;
        while idx < args.len() {
            if args[idx] == "--addr"
                && let Some(val) = args.get(idx + 1)
            {
                addr.clone_from(val);
                idx += 2;
            } else if args[idx] == "--grace-secs"
                && let Some(val) = args.get(idx + 1)
            {
                grace_secs = val.parse::<u64>()?;
                idx += 2;
            } else {
                idx += 1;
            }
        }
        let token = env_opt("RELEGA_INSPECT_TOKEN");
        let resp =
            run_drain_http(&addr, token.as_deref(), grace_secs, Duration::from_secs(30)).await?;
        println!("{resp}");
        return Ok(());
    }

    let otel_guard = if let Some(endpoint) = env_opt("OTEL_EXPORTER_OTLP_ENDPOINT") {
        let cfg = OtelConfig::new("relega-agent-example").with_endpoint(endpoint);
        let (layer, guard) = init_otel_layer(&cfg)?;
        let _ = registry().with(fmt::layer()).with(layer).try_init();
        Some(guard)
    } else {
        let _ = registry().with(fmt::layer()).try_init();
        None
    };

    let db_dir = PathBuf::from(env_opt("AGENT_DB_DIR").unwrap_or_else(|| String::from(".")));
    let bind_addr = env_opt("AGENT_BIND_ADDR").unwrap_or_else(|| String::from("127.0.0.1:8090"));
    let inspect_addr: SocketAddr = env_opt("INSPECT_BIND_ADDR")
        .unwrap_or_else(|| String::from("127.0.0.1:9091"))
        .parse()?;

    let model = env_opt("OPENAI_MODEL").unwrap_or_else(|| String::from("gpt-4o-mini"));
    let provider = if let Some(base_url) = env_opt("OLLAMA_BASE_URL") {
        ExampleLlmProvider::OpenAiCompat(OpenAiCompatProvider::new(base_url, None))
    } else if let Some(api_key) = env_opt("OPENAI_API_KEY") {
        let base =
            env_opt("OPENAI_BASE_URL").unwrap_or_else(|| String::from("https://api.openai.com/v1"));
        ExampleLlmProvider::OpenAiCompat(OpenAiCompatProvider::new(base, Some(api_key)))
    } else {
        ExampleLlmProvider::Demo
    };

    let mcp_token = env_opt("MCP_BEARER_TOKEN");
    let mcp_allow_mutations = matches!(
        env_opt("MCP_ALLOW_MUTATIONS").as_deref(),
        Some("1" | "true" | "TRUE")
    );

    let platform = Arc::new(build_agent_platform(
        &db_dir,
        provider,
        model,
        mcp_token,
        mcp_allow_mutations,
    )?);
    let recovered = platform.agent.recover_persisted_runs().await?;
    let pending_hitl = recovered
        .iter()
        .filter(|run| run.pending_approval.is_some())
        .count();
    info!(
        recovered_runs = recovered.len(),
        pending_hitl, "Restored durable agent runs into Inspect telemetry"
    );

    let inspect_handle = platform.inspect_host.spawn_tcp(inspect_addr).await?;
    let app = build_http_router(Arc::clone(&platform));
    let listener = TcpListener::bind(&bind_addr).await?;
    let local_addr = listener.local_addr()?;

    info!(
        web = %format!("http://{local_addr}"),
        mcp = %format!("http://{local_addr}/mcp"),
        inspect = %inspect_handle.base_url().unwrap_or_default(),
        "Relega Agent showcase ready (connect with `cargo run -p relega-observer -- --url http://{inspect_addr} --screen agents`)"
    );

    let server = serve(listener, app).with_graceful_shutdown(async {
        let _ = signal::ctrl_c().await;
    });
    if let Err(err) = server.await {
        warn!(error = %err, "HTTP showcase server stopped with error");
    }

    inspect_handle.shutdown().await;
    if let Some(guard) = otel_guard {
        guard.shutdown();
    }
    Ok(())
}
