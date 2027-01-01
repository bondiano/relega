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

/// Optional production deployment kit generated alongside the starter project.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeployKit {
    /// Do not generate container or Kubernetes manifests (default).
    #[default]
    None,
    /// Generate multi-stage `Dockerfile` and `.dockerignore`.
    Docker,
    /// Generate `Dockerfile`, `.dockerignore`, `docker-compose.yml`, and Prometheus/Grafana config.
    Compose,
    /// Generate `Dockerfile`, `.dockerignore`, and Kubernetes `StatefulSet` + Services + PDB YAML.
    K8s,
    /// Generate Docker, Docker Compose, and Kubernetes `StatefulSet` deployment kits.
    All,
}

impl DeployKit {
    const fn includes_docker(self) -> bool {
        !matches!(self, Self::None)
    }

    const fn includes_compose(self) -> bool {
        matches!(self, Self::Compose | Self::All)
    }

    const fn includes_k8s(self) -> bool {
        matches!(self, Self::K8s | Self::All)
    }
}

/// Input options for [`generate_project`].
#[derive(Clone, Debug)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "CLI project generator flags represent independent optional integrations"
)]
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
    /// Include `relega/slack` / `relega/omni-slack` native Slack adapter.
    pub slack: bool,
    /// Include `relega-sandbox` execution backend.
    pub sandbox: bool,
    /// Production deployment artifacts to scaffold (`--deploy docker|compose|k8s|all`).
    pub deploy: DeployKit,
    /// Relega crate version string written into `Cargo.toml` (for example `"0.4"`).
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

    let mut files = vec![
        (String::from("Cargo.toml"), cargo_toml),
        (String::from("src/main.rs"), main_rs),
        (String::from(".env.example"), env_example),
        (String::from("README.md"), readme),
    ];

    if opts.deploy.includes_docker() {
        files.push((String::from("Dockerfile"), render_dockerfile(opts)));
        files.push((String::from(".dockerignore"), render_dockerignore()));
    }
    if opts.deploy.includes_compose() {
        files.push((
            String::from("docker-compose.yml"),
            render_docker_compose(opts),
        ));
        files.push((
            String::from("deploy/prometheus.yml"),
            render_prometheus_yml(opts),
        ));
    }
    if opts.deploy.includes_k8s() {
        files.push((
            String::from("deploy/k8s/statefulset.yaml"),
            render_k8s_statefulset(opts),
        ));
        files.push((
            String::from("deploy/k8s/service.yaml"),
            render_k8s_services(opts),
        ));
        files.push((String::from("deploy/k8s/pdb.yaml"), render_k8s_pdb(opts)));
    }

    let mut files_written = Vec::with_capacity(files.len());
    for (rel, content) in files {
        let path = root.join(&rel);
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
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
    if opts.slack {
        features.push("omni-slack");
    }
    if opts.sandbox {
        features.push("sandbox");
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
    // The 0.4 starters target APIs that have not shipped on crates.io yet.
    let version = &opts.relega_version;
    let source = if version == "0.4" {
        format!(r#"git = "https://github.com/bondiano/relega.git", version = "{version}""#)
    } else {
        format!(r#"version = "{version}""#)
    };
    let _ = writeln!(
        out,
        "relega = {{ {source}, default-features = false, features = [{feat_list}] }}"
    );
    if opts.template == TemplateKind::Agent || opts.storage != StorageBackend::Memory {
        let _ = writeln!(out, "relega-storage = {{ {source} }}");
    }
    let backend = match opts.storage {
        StorageBackend::Memory => None,
        StorageBackend::Sqlite => Some("relega-sqlite"),
        StorageBackend::Postgres => Some("relega-postgres"),
        StorageBackend::Redis => Some("relega-redis"),
    };
    if let Some(name) = backend {
        let _ = writeln!(out, "{name} = {{ {source} }}");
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
        "    // To enable OTLP, compose `relega::otel::init_otel_layer` with the fmt layer before initializing the subscriber.\n"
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

async fn handle_command(cmd: Command, State(mut state): State<Session>, ctx: Ctx) -> BotResult<Session> {{
    match cmd {{
        Command::Start => {{
            ctx.answer("Welcome! Send /ping to test per-chat actor state.").await?;
            Ok(Change::Handled)
        }}
        Command::Ping => {{
            state.pings += 1;
            ctx.answer(format!("Pong #{{}}!", state.pings)).await?;
            Ok(Change::Set(state))
        }}
    }}
}}

#[tokio::main]
async fn main() -> Result<(), BotError> {{
    tracing_subscriber::fmt::init();
{otel_init}    let router = Router::new()
        .on(bot_commands::<Command>(), handle_command);

    relega::telegram::polling_from_env_with_session(router, Session::default)?.run().await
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
#[command(crate = relega::discord)]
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

    let router: Arc<DiscordRouter<ReqwestTransport>> = Arc::new(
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

use std::sync::Arc;

use relega::omni::prelude::*;
use serde::{{Deserialize, Serialize}};

{storage_note}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Profile {{
    visits: u64,
}}

struct Echo;

impl OmniActor for Echo {{
    type State = Profile;
    type Deps = ();

    fn deps(&self) -> Arc<()> {{ Arc::new(()) }}

    async fn handle(&self, state: &mut Profile, ctx: &OmniCtx, event: OmniEvent) {{
        if let OmniEvent::Text {{ text }} = event {{
            state.visits += 1;
            ctx.reply(format!("[visit #{{}}] {{text}}", state.visits));
        }}
    }}
}}

#[tokio::main]
async fn main() {{
    tracing_subscriber::fmt::init();
{otel_init}    // Run one local turn before connecting a channel adapter.
    let peer = ChannelPeer::web("demo-chat", "user-1");
    let key = OmniKey::per_channel(&peer);
    let ctx = OmniCtx::for_test(peer, key, OmniI18n::default());
    let mut profile = Profile::default();
    Echo.handle(&mut profile, &ctx, OmniEvent::from_text("Hello")).await;
    tracing::info!(visits = profile.visits, "Demo turn complete");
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
                "    // Wire MCP tools via `relega::mcp::McpClientPool` or expose actors via `relega::mcp::RelegaMcpServer`.\n"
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
    AgentConfig, DurableAgentRunner, GuardrailPipeline, OpenAiCompatProvider,
    PiiRedactionGuardrail, PromptInjectionGuardrail, ToolRegistry,
}};
use relega::omni::{{ChannelPeer, OmniKey}};

{storage_note}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {{
    tracing_subscriber::fmt::init();
{otel_init}{mcp_note}{voice_note}    let api_key = env::var("OPENAI_API_KEY").unwrap_or_else(|_| String::from("demo-key"));
    let model = env::var("LLM_MODEL").unwrap_or_else(|_| String::from("gpt-4o-mini"));
    let provider = Arc::new(OpenAiCompatProvider::new("https://api.openai.com/v1", Some(api_key)));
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
    if opts.slack {
        out.push_str("SLACK_BOT_TOKEN=xoxb-your-slack-bot-token\n");
        out.push_str("SLACK_APP_TOKEN=xapp-your-slack-app-token\n");
        out.push_str("SLACK_SIGNING_SECRET=your-slack-signing-secret\n");
    }
    if opts.otel {
        out.push_str("OTEL_EXPORTER_OTLP_ENDPOINT=http://127.0.0.1:4318\n");
    }
    out
}

fn render_readme(opts: &ProjectOptions) -> String {
    let mut out = format!(
        "# {}\n\nGenerated with `relega new` using the {:?} template and {:?} storage setting.\n\n## Run\n\nRun `cargo check` first. Export the variables used by `src/main.rs` in your shell before starting the program. See `.env.example` for names and sample values. The binary reads the process environment directly.\n\n```bash\ncargo run\n```\n",
        opts.name, opts.template, opts.storage
    );
    if opts.deploy.includes_docker() {
        out.push_str("\n## Container & Deployment\n\n```bash\ndocker build -t ");
        out.push_str(&opts.name);
        out.push_str(":latest .\n");
        if opts.deploy.includes_compose() {
            out.push_str(
                "test -f .env || cp .env.example .env\n# Set the required values in .env before starting Compose.\ndocker compose up -d\n",
            );
        }
        if opts.deploy.includes_k8s() {
            out.push_str("kubectl apply -f deploy/k8s/\n");
        }
        out.push_str("```\n");
    }
    out
}

fn render_dockerignore() -> String {
    String::from("target/\n.git/\n.env\n*.db\n*.db-wal\n*.db-shm\n")
}

fn render_dockerfile(opts: &ProjectOptions) -> String {
    let bin = &opts.name;
    format!(
        r#"# syntax=docker/dockerfile:1.7
FROM rust:1.94-bookworm AS builder
WORKDIR /app
RUN apt-get update && apt-get install -y --no-install-recommends pkg-config libssl-dev ca-certificates && rm -rf /var/lib/apt/lists/*
COPY . .
RUN cargo build --release --bin {bin} && cp /app/target/release/{bin} /usr/local/bin/app

FROM debian:bookworm-slim AS runtime-cluster
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates curl libssl3 && rm -rf /var/lib/apt/lists/* \
    && useradd --uid 10001 --create-home --shell /usr/sbin/nologin relega \
    && mkdir -p /var/lib/relega /etc/relega/tls && chown -R 10001:10001 /var/lib/relega /etc/relega
COPY --from=builder /usr/local/bin/app /usr/local/bin/app
USER 10001:10001
WORKDIR /var/lib/relega
EXPOSE 8080 7000 9091
ENTRYPOINT ["/usr/local/bin/app"]

FROM gcr.io/distroless/cc-debian12:nonroot AS runtime
COPY --from=builder /usr/local/bin/app /usr/local/bin/app
USER 65532:65532
EXPOSE 8080 9091
ENTRYPOINT ["/usr/local/bin/app"]
"#
    )
}

fn compose_storage_fragments(
    storage: StorageBackend,
) -> (&'static str, &'static str, &'static str) {
    match storage {
        StorageBackend::Postgres => (
            "      postgres:\n        condition: service_healthy\n",
            r#"
  postgres:
    image: pgvector/pgvector:pg17
    restart: unless-stopped
    environment:
      POSTGRES_USER: relega
      POSTGRES_PASSWORD: relega
      POSTGRES_DB: relega
    ports:
      - "5432:5432"
    volumes:
      - postgres_data:/var/lib/postgresql/data
    healthcheck:
      test: ["CMD-SHELL", "pg_isready -U relega -d relega"]
      interval: 5s
      timeout: 3s
      retries: 10
"#,
            "  postgres_data:\n",
        ),
        StorageBackend::Redis => (
            "      redis:\n        condition: service_healthy\n",
            r#"
  redis:
    image: valkey/valkey:8-alpine
    restart: unless-stopped
    command: ["valkey-server", "--appendonly", "yes"]
    ports:
      - "6379:6379"
    volumes:
      - redis_data:/data
    healthcheck:
      test: ["CMD", "valkey-cli", "ping"]
      interval: 5s
      timeout: 3s
      retries: 10
"#,
            "  redis_data:\n",
        ),
        StorageBackend::Memory | StorageBackend::Sqlite => ("", "", ""),
    }
}

fn render_docker_compose(opts: &ProjectOptions) -> String {
    let name = &opts.name;
    let (storage_dep, storage_svc, storage_vol) = compose_storage_fragments(opts.storage);
    let mut depends = String::from(storage_dep);
    depends.push_str("      jaeger:\n        condition: service_started\n");

    let mut extra_services = String::from(storage_svc);
    extra_services.push_str(
        r#"
  jaeger:
    image: jaegertracing/jaeger:2.4.0
    restart: unless-stopped
    ports:
      - "16686:16686"
      - "4318:4318"

  prometheus:
    image: prom/prometheus:v3.2.1
    restart: unless-stopped
    ports:
      - "9090:9090"
    volumes:
      - ./deploy/prometheus.yml:/etc/prometheus/prometheus.yml:ro

  grafana:
    image: grafana/grafana:11.5.2
    restart: unless-stopped
    depends_on:
      - prometheus
    environment:
      GF_SECURITY_ADMIN_USER: admin
      GF_SECURITY_ADMIN_PASSWORD: admin
    ports:
      - "3000:3000"
"#,
    );

    let mut volumes = String::from("  relega_data:\n");
    volumes.push_str(storage_vol);

    format!(
        r#"name: {name}

services:
  app:
    build:
      context: .
      target: runtime-cluster
    restart: unless-stopped
    env_file:
      - .env
    environment:
      OTEL_EXPORTER_OTLP_ENDPOINT: http://jaeger:4318
      OTEL_SERVICE_NAME: {name}
      RELEGA_INSPECT_ADDR: 0.0.0.0:9091
    depends_on:
{depends}    ports:
      - "8080:8080"
      - "9091:9091"
    volumes:
      - relega_data:/var/lib/relega
{extra_services}
volumes:
{volumes}"#
    )
}

fn render_prometheus_yml(opts: &ProjectOptions) -> String {
    format!(
        "global:\n  scrape_interval: 15s\nscrape_configs:\n  - job_name: {}\n    metrics_path: /metrics\n    static_configs:\n      - targets: [\"app:8080\"]\n",
        opts.name
    )
}

fn render_k8s_services(opts: &ProjectOptions) -> String {
    let name = &opts.name;
    format!(
        r"apiVersion: v1
kind: Service
metadata:
  name: {name}-headless
spec:
  clusterIP: None
  publishNotReadyAddresses: true
  selector:
    app: {name}
  ports:
    - name: cluster
      port: 7000
      targetPort: cluster
    - name: inspect
      port: 9091
      targetPort: inspect
---
apiVersion: v1
kind: Service
metadata:
  name: {name}
spec:
  type: ClusterIP
  selector:
    app: {name}
  ports:
    - name: http
      port: 8080
      targetPort: http
    - name: inspect
      port: 9091
      targetPort: inspect
"
    )
}

fn render_k8s_statefulset(opts: &ProjectOptions) -> String {
    let name = &opts.name;
    format!(
        r#"apiVersion: apps/v1
kind: StatefulSet
metadata:
  name: {name}
spec:
  serviceName: {name}-headless
  replicas: 3
  podManagementPolicy: Parallel
  selector:
    matchLabels:
      app: {name}
  template:
    metadata:
      labels:
        app: {name}
    spec:
      terminationGracePeriodSeconds: 60
      securityContext:
        runAsNonRoot: true
        runAsUser: 10001
        fsGroup: 10001
      containers:
        - name: {name}
          image: ghcr.io/your-org/{name}:latest
          securityContext:
            allowPrivilegeEscalation: false
            readOnlyRootFilesystem: true
            capabilities:
              drop: ["ALL"]
          ports:
            - name: http
              containerPort: 8080
            - name: cluster
              containerPort: 7000
            - name: inspect
              containerPort: 9091
          env:
            - name: RELEGA_DATA_DIR
              value: /var/lib/relega
            - name: RELEGA_CLUSTER_SEEDS
              value: "1={name}-0.{name}-headless.default.svc.cluster.local:7000,2={name}-1.{name}-headless.default.svc.cluster.local:7000,3={name}-2.{name}-headless.default.svc.cluster.local:7000"
          livenessProbe:
            httpGet:
              path: /healthz
              port: http
          readinessProbe:
            httpGet:
              path: /readyz
              port: http
          lifecycle:
            preStop:
              exec:
                command:
                  - /bin/sh
                  - -c
                  - "curl -fsS -X POST http://127.0.0.1:9091/_relega/cluster/drain || true; sleep 20"
          volumeMounts:
            - name: data
              mountPath: /var/lib/relega
            - name: cluster-mtls
              mountPath: /etc/relega/tls
              readOnly: true
      volumes:
        - name: cluster-mtls
          secret:
            secretName: {name}-cluster-mtls
            defaultMode: 0400
  volumeClaimTemplates:
    - metadata:
        name: data
      spec:
        accessModes: ["ReadWriteOnce"]
        resources:
          requests:
            storage: 10Gi
"#
    )
}

fn render_k8s_pdb(opts: &ProjectOptions) -> String {
    let name = &opts.name;
    format!(
        r"apiVersion: policy/v1
kind: PodDisruptionBudget
metadata:
  name: {name}
spec:
  minAvailable: 2
  selector:
    matchLabels:
      app: {name}
"
    )
}
