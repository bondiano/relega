//! CLI entry point for `relega-observer` (`cargo relega inspect`).

use std::env;
#[cfg(unix)]
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::Parser;
use relega_observer::client::{Endpoint, NodeTarget};
use relega_observer::demo::DemoSandbox;
use relega_observer::model::{ModelConfig, Screen};
use relega_observer::runner::{RunOptions, run_tui};

#[derive(Debug, Parser)]
#[command(
    name = "relega-observer",
    about = "Interactive BEAM-Observer-style MVU ratatui TUI for live Relega runtimes"
)]
struct Cli {
    /// One or more `relega-inspect` HTTP base URLs (repeatable for multi-node switching).
    #[arg(long = "url", value_name = "URL")]
    urls: Vec<String>,

    /// Optional Unix domain socket path for local-only `relega-inspect` servers.
    #[cfg(unix)]
    #[arg(long = "uds", value_name = "PATH")]
    uds: Vec<PathBuf>,

    /// Optional Bearer token sent in `Authorization: Bearer <token>` (also reads `RELEGA_INSPECT_TOKEN`).
    #[arg(long)]
    token: Option<String>,

    /// Poll interval in milliseconds.
    #[arg(long, default_value_t = 500)]
    refresh_ms: u64,

    /// Spawn a live in-process demo runtime + durable host + traffic generator and attach to it.
    #[arg(long)]
    demo: bool,

    /// Initial screen to open (`hub`, `overview`, `actors`, `routes`, `durable`, `cluster`, `tap`).
    #[arg(long, default_value = "hub", value_name = "SCREEN")]
    screen: String,

    /// Disable ANSI/true-color styling (also enabled automatically when `NO_COLOR` is set).
    #[arg(long)]
    no_color: bool,

    /// Disable `tachyonfx` screen & row transitions.
    #[arg(long)]
    no_motion: bool,
}

#[tokio::main(flavor = "multi_thread", worker_threads = 3)]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let refresh = Duration::from_millis(cli.refresh_ms.max(100));
    let Some(initial_screen) = Screen::from_cli_name(&cli.screen) else {
        eprintln!(
            "unknown --screen `{}`; expected one of: hub, overview, actors, routes, durable, cluster, tap",
            cli.screen
        );
        return ExitCode::FAILURE;
    };

    let color = !cli.no_color && env::var_os("NO_COLOR").is_none();
    let motion = color && !cli.no_motion;
    let token = cli.token.or_else(|| env::var("RELEGA_INSPECT_TOKEN").ok());

    let (targets, demo_sandbox, first_is_demo) = if cli.demo {
        match DemoSandbox::start().await {
            Ok(sandbox) => (vec![sandbox.target.clone()], Some(sandbox), true),
            Err(err) => {
                eprintln!("failed to start demo sandbox: {err}");
                return ExitCode::FAILURE;
            }
        }
    } else {
        let mut targets = Vec::new();
        for raw in &cli.urls {
            match Endpoint::parse_http_url(raw) {
                Ok(endpoint) => targets.push(NodeTarget {
                    label: endpoint.display_label(),
                    endpoint,
                    token: token.clone(),
                }),
                Err(err) => {
                    eprintln!("{err}");
                    return ExitCode::FAILURE;
                }
            }
        }
        #[cfg(unix)]
        for path in &cli.uds {
            let endpoint = Endpoint::Uds { path: path.clone() };
            targets.push(NodeTarget {
                label: endpoint.display_label(),
                endpoint,
                token: token.clone(),
            });
        }
        if targets.is_empty() {
            let endpoint = Endpoint::Tcp {
                host: String::from("127.0.0.1"),
                port: 9091,
            };
            targets.push(NodeTarget {
                label: endpoint.display_label(),
                endpoint,
                token,
            });
        }
        (targets, None, false)
    };

    let options = RunOptions {
        config: ModelConfig {
            initial_screen,
            color,
            motion,
            first_is_demo,
        },
        refresh_interval: refresh,
    };

    match run_tui(targets, demo_sandbox, options).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("relega-observer error: {err}");
            ExitCode::FAILURE
        }
    }
}
