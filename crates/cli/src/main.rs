//! Standalone `relega` CLI entry point (`relega new`, `relega doctor`).

use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand, ValueEnum};
use relega_cli::{
    CheckStatus, DeployKit, OverwritePolicy, ProjectOptions, StorageBackend, TemplateKind,
    generate_project, run_doctor,
};

#[derive(Debug, Parser)]
#[command(
    name = "relega",
    version,
    about = "Scaffold and diagnose Relega Telegram, Discord, Omni-Channel, and AI Agent projects"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Generate a new standalone Relega Rust project
    New {
        /// Project / directory name (for example `my-agent`)
        name: String,
        /// Starter template architecture
        #[arg(long, value_enum, default_value_t = CliTemplate::Telegram)]
        template: CliTemplate,
        /// Durable storage backend wired into the project
        #[arg(long, value_enum, default_value_t = CliStorage::Memory)]
        storage: CliStorage,
        /// Enable OpenTelemetry OTLP exporter (`relega-otel`)
        #[arg(long)]
        otel: bool,
        /// Enable Model Context Protocol server/client (`relega-mcp`)
        #[arg(long)]
        mcp: bool,
        /// Enable pure-Rust Voice AI pipeline (`relega-voice`)
        #[arg(long)]
        voice: bool,
        /// Enable native Slack adapter (`relega-slack` + `omni-slack`)
        #[arg(long)]
        slack: bool,
        /// Enable code/command execution sandbox (`relega-sandbox`)
        #[arg(long)]
        sandbox: bool,
        /// Generate production deployment kit files (`docker`, `compose`, `k8s`, or `all`)
        #[arg(long, value_enum)]
        deploy: Option<CliDeployKit>,
        /// Parent output directory (defaults to current working directory)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Overwrite existing files if target directory is non-empty
        #[arg(long)]
        force: bool,
    },
    /// Inspect Rust toolchain MSRV, local services (Docker/Redis/Postgres/SQLite), and Cargo.toml
    Doctor {
        /// Project directory to inspect (defaults to current working directory)
        #[arg(long)]
        dir: Option<PathBuf>,
        /// Emit machine-readable JSON diagnostics
        #[arg(long)]
        json: bool,
    },
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliTemplate {
    Telegram,
    Discord,
    Omni,
    Agent,
}

impl From<CliTemplate> for TemplateKind {
    fn from(value: CliTemplate) -> Self {
        match value {
            CliTemplate::Telegram => Self::Telegram,
            CliTemplate::Discord => Self::Discord,
            CliTemplate::Omni => Self::Omni,
            CliTemplate::Agent => Self::Agent,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliStorage {
    Memory,
    Sqlite,
    Postgres,
    Redis,
}

impl From<CliStorage> for StorageBackend {
    fn from(value: CliStorage) -> Self {
        match value {
            CliStorage::Memory => Self::Memory,
            CliStorage::Sqlite => Self::Sqlite,
            CliStorage::Postgres => Self::Postgres,
            CliStorage::Redis => Self::Redis,
        }
    }
}

#[derive(Clone, Copy, Debug, ValueEnum)]
enum CliDeployKit {
    Docker,
    Compose,
    K8s,
    All,
}

impl From<CliDeployKit> for DeployKit {
    fn from(value: CliDeployKit) -> Self {
        match value {
            CliDeployKit::Docker => Self::Docker,
            CliDeployKit::Compose => Self::Compose,
            CliDeployKit::K8s => Self::K8s,
            CliDeployKit::All => Self::All,
        }
    }
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Command::New {
            name,
            template,
            storage,
            otel,
            mcp,
            voice,
            slack,
            sandbox,
            deploy,
            dir,
            force,
        } => {
            let parent = dir.unwrap_or_else(|| PathBuf::from("."));
            let opts = ProjectOptions {
                name,
                template: template.into(),
                storage: storage.into(),
                otel,
                mcp,
                voice,
                slack,
                sandbox,
                deploy: deploy.map_or(DeployKit::None, Into::into),
                relega_version: String::from("0.4"),
                overwrite: if force {
                    OverwritePolicy::Force
                } else {
                    OverwritePolicy::Refuse
                },
            };
            match generate_project(&parent, &opts) {
                Ok(created) => {
                    println!("Created Relega project at {}", created.root.display());
                    for file in &created.files_written {
                        println!("  + {}", file.display());
                    }
                    println!("\nNext steps:");
                    println!("  cd {}", created.root.display());
                    println!("  cargo check");
                    println!("  # Export the variables needed by src/main.rs (see .env.example)");
                    println!("  cargo run");
                    ExitCode::SUCCESS
                }
                Err(err) => {
                    eprintln!("error: {err}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Doctor { dir, json } => {
            let target = dir.unwrap_or_else(|| PathBuf::from("."));
            let report = run_doctor(&target);
            if json {
                match serde_json::to_string_pretty(&report) {
                    Ok(s) => println!("{s}"),
                    Err(err) => {
                        eprintln!("error serializing doctor report: {err}");
                        return ExitCode::FAILURE;
                    }
                }
            } else {
                println!("Relega Doctor ({})", report.target_dir);
                for check in &report.checks {
                    let badge = match check.status {
                        CheckStatus::Ok => "[OK]  ",
                        CheckStatus::Warn => "[WARN]",
                        CheckStatus::Fail => "[FAIL]",
                    };
                    println!("  {badge} {}: {}", check.name, check.detail);
                }
            }
            if report.has_failures() {
                ExitCode::FAILURE
            } else {
                ExitCode::SUCCESS
            }
        }
    }
}
