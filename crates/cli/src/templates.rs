//! Template rendering and project scaffolding for `relega new`.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};

use crate::CliError;

/// Project template selected via `relega new --template <kind>`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateKind {
    /// Telegram Bot API 10.5 bot with `#[derive(BotCommands)]` and polling/webhook runner.
    Telegram,
    /// Native Discord API v10 bot with `#[derive(SlashCommands)]`, `HybridCtx`, and Gateway sharding.
    Discord,
    /// Omni-channel shared actor serving Telegram, Discord, and WebSocket from one handler.
    Omni,
    /// Durable `ReAct` AI Agent with `ToolRegistry`, guardrails, optional MCP, `OTel`, and Voice.
    Agent,
}

/// Optional durable storage backend wired into generated `Cargo.toml` and `src/main.rs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StorageBackend {
    /// In-memory storage (`relega-storage::MemoryDurableHost`).
    #[default]
    Memory,
    /// Single-host WAL SQLite (`relega-sqlite::SqliteDurableHost` + `SqliteMemoryStore`).
    Sqlite,
    /// Multi-worker PostgreSQL (`relega-postgres::PostgresDurableHost` + `PostgresMemoryStore`).
    Postgres,
    /// Multi-worker Redis / Valkey (`relega-redis::RedisDurableHost`).
    Redis,
}

/// Controls behavior when the target output directory already exists.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum OverwritePolicy {
    /// Fail with [`CliError::TargetExists`] if target directory exists.
    #[default]
    Refuse,
    /// Overwrite generated files in place.
    Force,
}

/// Input options for [`generate_project`].
#[derive(Clone, Debug)]
pub struct ProjectOptions {
    /// Valid Cargo crate/directory name.
    pub name: String,
    /// Starter template kind.
    pub template: TemplateKind,
    /// Storage backend to include.
    pub storage: StorageBackend,
    /// Include `relega/otel` OpenTelemetry setup.
    pub otel: bool,
    /// Include `relega/mcp-server` & `relega/mcp-client`.
    pub mcp: bool,
    /// Include `relega/voice` pure-Rust voice pipeline.
    pub voice: bool,
    /// Relega crate version string written into `Cargo.toml` (for example `"0.2"`).
    pub relega_version: String,
    /// Overwrite behavior when the target directory already exists.
    pub overwrite: OverwritePolicy,
}

/// Summary returned by [`generate_project`].
#[derive(Clone, Debug)]
pub struct GeneratedProject {
    /// Root path of the created project directory.
    pub root: PathBuf,
    /// Paths of every file written relative to `parent_dir`.
    pub files_written: Vec<PathBuf>,
}

/// Validate that `name` is a safe Cargo package name with no path separators or traversal.
pub fn validate_project_name(name: &str) -> Result<(), CliError> {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err(CliError::InvalidProjectName(name.to_owned()));
    };
    if !first.is_ascii_alphabetic() {
        return Err(CliError::InvalidProjectName(name.to_owned()));
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
        return Err(CliError::InvalidProjectName(name.to_owned()));
    }
    Ok(())
}

/// Generate a standalone Relega project under `parent_dir/<opts.name>`.
pub fn generate_project(
    parent_dir: &Path,
    opts: &ProjectOptions,
) -> Result<GeneratedProject, CliError> {
    validate_project_name(&opts.name)?;
    let root = parent_dir.join(&opts.name);
    if root.exists() && opts.overwrite == OverwritePolicy::Refuse {
        return Err(CliError::TargetExists(root.display().to_string()));
    }
    fs::create_dir_all(root.join("src"))?;

    let cargo_toml = render_cargo_toml(opts);
    let main_rs = render_main_rs(opts);
    let env_example = render_env_example(opts);
    let readme = render_readme(opts);

    let files = [
        ("Cargo.toml", cargo_toml),
        ("src/main.rs", main_rs),
        (".env.example", env_example),
        ("README.md", readme),
    ];
    let mut files_written = Vec::with_capacity(files.len());
    for (rel, content) in files {
        let path = root.join(rel);
        fs::write(&path, content)?;
        files_written.push(path);
    }

    Ok(GeneratedProject {
        root,
        files_written,
    })
}

fn render_cargo_toml(opts: &ProjectOptions) -> String {
    let mut features = match opts.template {
        TemplateKind::Telegram => vec!["telegram", "reqwest", "tokio", "flow"],
        TemplateKind::Discord => vec!["discord", "discord-gateway", "discord-reqwest"],
        TemplateKind::Omni => vec!["omni-runners"],
        TemplateKind::Agent => vec!["agent-providers", "agui"],
    };
    if opts.storage != StorageBackend::Memory && opts.template != TemplateKind::Discord {
        features.push("storage");
    }
    if opts.otel {
        features.push("otel");
    }
    if opts.mcp {
        features.push("mcp-client");
        features.push("mcp-server");
    }
    if opts.voice {
        features.push("voice-all");
    }

    let feat_list = features
        .iter()
        .map(|f| format!("\"{f}\""))
        .collect::<Vec<_>>()
        .join(", ");

    let mut out = String::new();
    let _ = writeln!(out, "[package]");
    let _ = writeln!(out, "name = \"{}\"", opts.name);
    let _ = writeln!(out, "version = \"0.1.0\"");
    let _ = writeln!(out, "edition = \"2024\"");
    let _ = writeln!(out, "rust-version = \"1.94\"");
    let _ = writeln!(out);
    let _ = writeln!(out, "[dependencies]");
    let _ = writeln!(
        out,
        "relega = {{ version = \"{}\", default-features = false, features = [{feat_list}] }}",
        opts.relega_version
    );
    match opts.storage {
        StorageBackend::Memory => {
            if opts.template == TemplateKind::Agent {
                let _ = writeln!(out, "relega-storage = \"{}\"", opts.relega_version);
            }
        }
        StorageBackend::Sqlite => {
            let _ = writeln!(out, "relega-storage = \"{}\"", opts.relega_version);
            let _ = writeln!(out, "relega-sqlite = \"{}\"", opts.relega_version);
        }
        StorageBackend::Postgres => {
            let _ = writeln!(out, "relega-storage = \"{}\"", opts.relega_version);
            let _ = writeln!(out, "relega-postgres = \"{}\"", opts.relega_version);
        }
        StorageBackend::Redis => {
            let _ = writeln!(out, "relega-storage = \"{}\"", opts.relega_version);
            let _ = writeln!(out, "relega-redis = \"{}\"", opts.relega_version);
        }
    }
    let _ = writeln!(
        out,
        "serde = {{ version = \"1\", features = [\"derive\"] }}"
    );
    let _ = writeln!(out, "serde_json = \"1\"");
    let _ = writeln!(
        out,
        "tokio = {{ version = \"1\", features = [\"macros\", \"rt-multi-thread\", \"signal\"] }}"
    );
    let _ = writeln!(out, "tracing = \"0.1\"");
    let _ = writeln!(out, "tracing-subscriber = \"0.3\"");
    out
}

#[expect(
    clippy::too_many_lines,
    reason = "renders four self-contained starter main.rs templates"
)]
fn render_main_rs(opts: &ProjectOptions) -> String {
    let otel_init = if opts.otel {
        "    // Enable OTLP tracing via `relega::otel::init_otel(OtelConfig::from_env())` when OTEL_EXPORTER_OTLP_ENDPOINT is set.\n"
    } else {
        ""
    };
    let storage_note = match opts.storage {
        StorageBackend::Memory => {
            "// Storage: in-memory (swap to SQLite, PostgreSQL, or Redis with `--storage`)."
        }
        StorageBackend::Sqlite => {
            "// Storage: SQLite WAL (`relega_sqlite::SqliteDurableHost::open(\"state.db\")?`)."
        }
        StorageBackend::Postgres => {
            "// Storage: PostgreSQL (`relega_postgres::PostgresDurableHost::connect(&std::env::var(\"DATABASE_URL\")?).await?`)."
        }
        StorageBackend::Redis => {
            "// Storage: Redis / Valkey (`relega_redis::RedisDurableHost::connect(&std::env::var(\"REDIS_URL\")?).await?`)."
        }
    };

    match opts.template {
        TemplateKind::Telegram => format!(
            r#"//! Starter Telegram Bot API 10.5 bot generated by `relega new`.

use std::error::Error;

use relega::telegram::prelude::*;

{storage_note}

#[derive(Clone, Debug, Default)]
struct Session {{
    pings: u64,
}}

#[derive(Clone, Debug, BotCommands)]
enum Command {{
    #[command(description = "Show welcome message")]
    Start,
    #[command(description = "Check bot latency and session counter")]
    Ping,
}}

async fn handle_command(cmd: Command, mut state: State<Session>, ctx: Ctx) -> BotResult<Session> {{
    match cmd {{
        Command::Start => {{
            ctx.answer("Welcome! Send /ping to test per-chat actor state.").await?;
            Ok(Change::Handled)
        }}
        Command::Ping => {{
            state.pings += 1;
            ctx.answer(format!("Pong #{{}}!", state.pings)).await?;
            Ok(Change::Set(state.into_inner()))
        }}
    }}
}}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {{
    tracing_subscriber::fmt::init();
{otel_init}    let router = Router::<Session>::new()
        .on(bot_commands::<Command>(), handle_command);

    relega::telegram::polling_from_env(router)?.run().await?;
    Ok(())
}}
"#
        ),
        TemplateKind::Discord => format!(
            r#"//! Starter native Discord API v10 bot generated by `relega new`.

use std::env;
use std::error::Error;
use std::sync::Arc;

use relega::discord::prelude::*;

{storage_note}

#[derive(Debug, SlashCommands)]
enum BotCmd {{
    #[command(description = "Ping the bot via /ping or !ping")]
    Ping,
    #[command(description = "Echo a message")]
    Echo {{
        #[arg(description = "Message to repeat")]
        text: String,
    }},
}}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {{
    tracing_subscriber::fmt::init();
{otel_init}    let token = env::var("DISCORD_TOKEN")?;
    let client = Arc::new(discord(&token)?);
    let cache = Arc::new(InMemoryCache::with_defaults());

    let router = Arc::new(
        DiscordRouter::new()
            .hybrid("!", |ctx: Arc<HybridCtx<_>>, cmd: BotCmd| async move {{
                match cmd {{
                    BotCmd::Ping => ctx.reply("Pong!").await?,
                    BotCmd::Echo {{ text }} => ctx.reply(text).await?,
                }}
                Ok(())
            }})
            .allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT),
    );
    let intents = router.validated_intents()?;
    tracing::info!(?intents, commands = router.command_specs().len(), "Discord router ready");
    let _ = (client, cache);
    Ok(())
}}
"#
        ),
        TemplateKind::Omni => format!(
            r#"//! Starter Omni-Channel shared actor generated by `relega new`.

use std::error::Error;

use relega::omni::prelude::*;

{storage_note}

#[derive(Clone, Debug, Default)]
struct Profile {{
    visits: u64,
}}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {{
    tracing_subscriber::fmt::init();
{otel_init}    let router = OmniRouter::<Profile>::new().on_text(|ctx: OmniCtx<Profile>, text: String| async move {{
        let mut next = ctx.state().clone();
        next.visits += 1;
        ctx.reply_text(format!("[visit #{{}}] {{text}}", next.visits));
        Ok(next)
    }});
    let _ = router;
    tracing::info!("OmniRouter initialized for Telegram, Discord, and WebSocket channels");
    Ok(())
}}
"#
        ),
        TemplateKind::Agent => {
            let host_expr = match opts.storage {
                StorageBackend::Memory => "relega_storage::MemoryDurableHost::default()",
                StorageBackend::Sqlite => "relega_sqlite::SqliteDurableHost::open(\"agent.db\")?",
                StorageBackend::Postgres => {
                    "relega_postgres::PostgresDurableHost::connect(&env::var(\"DATABASE_URL\")?).await?"
                }
                StorageBackend::Redis => {
                    "relega_redis::RedisDurableHost::connect(&env::var(\"REDIS_URL\")?).await?"
                }
            };
            let mcp_note = if opts.mcp {
                "    // Wire MCP tools via `relega::mcp::McpClient` or expose actors via `relega::mcp::RelegaMcpServer`.\n"
            } else {
                ""
            };
            let voice_note = if opts.voice {
                "    // Wire Voice AI via `relega::voice::VoiceAgentPipeline` or `OpenAiRealtimeClient`.\n"
            } else {
                ""
            };
            format!(
                r#"//! Starter Durable AI Agent generated by `relega new`.

use std::env;
use std::error::Error;
use std::sync::Arc;

use relega::agent::{{
    AgentConfig, DurableAgentRunner, GuardrailPipeline, OpenAiCompatConfig, OpenAiCompatProvider,
    PiiRedactionGuardrail, PromptInjectionGuardrail, ToolRegistry,
}};
use relega::omni::{{ChannelPeer, OmniKey}};

{storage_note}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {{
    tracing_subscriber::fmt::init();
{otel_init}{mcp_note}{voice_note}    let api_key = env::var("OPENAI_API_KEY").unwrap_or_else(|_| String::from("demo-key"));
    let model = env::var("LLM_MODEL").unwrap_or_else(|_| String::from("gpt-4o-mini"));
    let provider = Arc::new(OpenAiCompatProvider::new(OpenAiCompatConfig::openai(api_key, &model)));
    let host = {host_expr};

    let guardrails = GuardrailPipeline::new()
        .with_input(PromptInjectionGuardrail::new())
        .with_output(PiiRedactionGuardrail::new());

    let runner = DurableAgentRunner::new(
        AgentConfig::new("{name}", &model),
        provider,
        ToolRegistry::new(),
        host,
    )
    .with_guardrails(guardrails);

    let peer = ChannelPeer::web("demo-chat", "user-1");
    let key = OmniKey::per_channel(&peer);
    tracing::info!(actor = %key.storage_key(), "DurableAgentRunner ready");
    let _ = runner;
    Ok(())
}}
"#,
                name = opts.name
            )
        }
    }
}

fn render_env_example(opts: &ProjectOptions) -> String {
    let mut out = String::from("RUST_LOG=info\n");
    match opts.template {
        TemplateKind::Telegram => out.push_str("BOT_TOKEN=123456:your-telegram-token\n"),
        TemplateKind::Discord => {
            out.push_str("DISCORD_TOKEN=your-discord-bot-token\n");
            out.push_str("DISCORD_APP_ID=123456789012345678\n");
        }
        TemplateKind::Omni => {
            out.push_str("BOT_TOKEN=123456:your-telegram-token\n");
            out.push_str("DISCORD_TOKEN=your-discord-bot-token\n");
        }
        TemplateKind::Agent => {
            out.push_str("OPENAI_API_KEY=sk-...\n");
            out.push_str("LLM_MODEL=gpt-4o-mini\n");
        }
    }
    match opts.storage {
        StorageBackend::Memory | StorageBackend::Sqlite => {}
        StorageBackend::Postgres => {
            out.push_str("DATABASE_URL=postgres://relega:relega@127.0.0.1:5432/relega\n");
        }
        StorageBackend::Redis => {
            out.push_str("REDIS_URL=redis://127.0.0.1:6379/\n");
        }
    }
    if opts.otel {
        out.push_str("OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318\n");
    }
    out
}

fn render_readme(opts: &ProjectOptions) -> String {
    format!(
        "# {}\n\nGenerated with `relega new --template {:?} --storage {:?}`.\n\n## Run\n\n```bash\ncp .env.example .env\ncargo run\n```\n",
        opts.name, opts.template, opts.storage
    )
}
