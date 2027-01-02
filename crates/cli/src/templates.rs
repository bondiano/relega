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

impl TemplateKind {
    /// All four starter templates in canonical matrix order.
    pub const ALL: [Self; 4] = [Self::Telegram, Self::Discord, Self::Omni, Self::Agent];

    /// CLI flag value (`telegram`, `discord`, `omni`, `agent`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Telegram => "telegram",
            Self::Discord => "discord",
            Self::Omni => "omni",
            Self::Agent => "agent",
        }
    }
}

/// Optional durable storage backend wired into generated `Cargo.toml` and `src/main.rs`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StorageBackend {
    /// In-memory storage (`relega-storage::MemoryStore` / `MemoryDurableHost`).
    #[default]
    Memory,
    /// Single-host WAL SQLite (`relega-sqlite::SqliteStore` / `SqliteDurableHost`).
    Sqlite,
    /// Multi-worker PostgreSQL (`relega-postgres::PostgresKvStore` / `PostgresDurableHost`).
    Postgres,
    /// Multi-worker Redis / Valkey (`relega-redis::RedisKvStore` / `RedisDurableHost`).
    Redis,
}

impl StorageBackend {
    /// All four storage backends in canonical matrix order.
    pub const ALL: [Self; 4] = [Self::Memory, Self::Sqlite, Self::Postgres, Self::Redis];

    /// CLI flag value (`memory`, `sqlite`, `postgres`, `redis`).
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::Redis => "redis",
        }
    }
}

/// Support level and expected verification outcome for one `(TemplateKind, StorageBackend)` pair.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StarterSupport {
    /// Combination is supported and wired end-to-end into `Cargo.toml` and `src/main.rs`.
    Supported {
        /// Whether restart-persistence tests run offline without external servers.
        offline_testable: bool,
        /// Environment variables required to connect to external storage services at runtime.
        requires_env: &'static [&'static str],
        /// Storage crate wired into `Cargo.toml`.
        storage_crate: &'static str,
        /// Expected restart behavior verified by the generated test suite.
        expected_behavior: &'static str,
    },
    /// Combination is explicitly rejected before creating any files.
    Unsupported {
        /// Human-readable reason shown to the user before creating any files.
        reason: &'static str,
    },
}

/// One cell of the 4x4 `(template, storage)` starter support matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StarterMatrixEntry {
    /// Starter template.
    pub template: TemplateKind,
    /// Selected storage backend.
    pub storage: StorageBackend,
    /// Support status and expected test/runtime contract.
    pub support: StarterSupport,
}

const fn matrix_entry(template: TemplateKind, storage: StorageBackend) -> StarterMatrixEntry {
    let support = match storage {
        StorageBackend::Memory => StarterSupport::Supported {
            offline_testable: true,
            requires_env: &[],
            storage_crate: "relega-storage",
            expected_behavior: "in-memory state resets on process restart (counter returns 1 after restart)",
        },
        StorageBackend::Sqlite => StarterSupport::Supported {
            offline_testable: true,
            requires_env: &[],
            storage_crate: "relega-sqlite",
            expected_behavior: "SQLite WAL file persists state across process restart (counter returns 3 after two pre-restart events)",
        },
        StorageBackend::Postgres => StarterSupport::Supported {
            offline_testable: false,
            requires_env: &["DATABASE_URL"],
            storage_crate: "relega-postgres",
            expected_behavior: "PostgreSQL persists state across process restart when DATABASE_URL is reachable",
        },
        StorageBackend::Redis => StarterSupport::Supported {
            offline_testable: false,
            requires_env: &["REDIS_URL"],
            storage_crate: "relega-redis",
            expected_behavior: "Redis/Valkey persists state across process restart when REDIS_URL is reachable",
        },
    };
    StarterMatrixEntry {
        template,
        storage,
        support,
    }
}

/// Complete 16-entry `(4 templates x 4 storage backends)` starter support matrix.
pub const STARTER_MATRIX: [StarterMatrixEntry; 16] = [
    matrix_entry(TemplateKind::Telegram, StorageBackend::Memory),
    matrix_entry(TemplateKind::Telegram, StorageBackend::Sqlite),
    matrix_entry(TemplateKind::Telegram, StorageBackend::Postgres),
    matrix_entry(TemplateKind::Telegram, StorageBackend::Redis),
    matrix_entry(TemplateKind::Discord, StorageBackend::Memory),
    matrix_entry(TemplateKind::Discord, StorageBackend::Sqlite),
    matrix_entry(TemplateKind::Discord, StorageBackend::Postgres),
    matrix_entry(TemplateKind::Discord, StorageBackend::Redis),
    matrix_entry(TemplateKind::Omni, StorageBackend::Memory),
    matrix_entry(TemplateKind::Omni, StorageBackend::Sqlite),
    matrix_entry(TemplateKind::Omni, StorageBackend::Postgres),
    matrix_entry(TemplateKind::Omni, StorageBackend::Redis),
    matrix_entry(TemplateKind::Agent, StorageBackend::Memory),
    matrix_entry(TemplateKind::Agent, StorageBackend::Sqlite),
    matrix_entry(TemplateKind::Agent, StorageBackend::Postgres),
    matrix_entry(TemplateKind::Agent, StorageBackend::Redis),
];

/// Return the full 16-cell `(template, storage)` support matrix.
#[must_use]
pub const fn starter_matrix() -> &'static [StarterMatrixEntry] {
    &STARTER_MATRIX
}

/// Look up the matrix entry for `(template, storage)`.
#[must_use]
pub const fn starter_entry(template: TemplateKind, storage: StorageBackend) -> StarterMatrixEntry {
    matrix_entry(template, storage)
}

/// Validate project options before creating any directories or files.
///
/// Rejects unsupported template/storage combinations, empty Relega version strings, and
/// addon flags that would violate template isolation (for example adding `--slack` to a
/// Telegram-free Discord starter) before touching the filesystem.
pub fn validate_project_options(opts: &ProjectOptions) -> Result<StarterMatrixEntry, CliError> {
    validate_project_name(&opts.name)?;
    if opts.relega_version.trim().is_empty() {
        return Err(CliError::UnsupportedCombination {
            template: opts.template,
            storage: opts.storage,
            reason: String::from("relega_version must be non-empty"),
        });
    }
    let entry = starter_entry(opts.template, opts.storage);
    if let StarterSupport::Unsupported { reason } = entry.support {
        return Err(CliError::UnsupportedCombination {
            template: opts.template,
            storage: opts.storage,
            reason: reason.to_owned(),
        });
    }
    if opts.template == TemplateKind::Discord && opts.slack {
        return Err(CliError::UnsupportedCombination {
            template: opts.template,
            storage: opts.storage,
            reason: String::from(
                "`--slack` requires the multi-channel `omni` or `agent` template; use `--template omni --slack` to keep the `discord` template isolated",
            ),
        });
    }
    Ok(entry)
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
    let _entry = validate_project_options(opts)?;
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
    let _ = writeln!(out, "relega-storage = {{ {source} }}");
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
    let _ = writeln!(
        out,
        "tracing-subscriber = {{ version = \"0.3\", default-features = false, features = [\"fmt\", \"registry\"] }}"
    );
    out
}

fn render_main_rs(opts: &ProjectOptions) -> String {
    let otel_init = if opts.otel {
        "    // To enable OTLP, compose `relega::otel::init_otel_layer` with the fmt layer before initializing the subscriber.\n"
    } else {
        ""
    };
    match opts.template {
        TemplateKind::Telegram => render_telegram_main(opts, otel_init),
        TemplateKind::Discord => render_discord_main(opts, otel_init),
        TemplateKind::Omni => render_omni_main(opts, otel_init),
        TemplateKind::Agent => render_agent_main(opts, otel_init),
    }
}

fn kv_open_snippet(storage: StorageBackend, default_db: &str) -> &'static str {
    match storage {
        StorageBackend::Memory => "let store = relega_storage::MemoryStore::default();",
        StorageBackend::Sqlite => match default_db {
            "discord.db" => {
                "let db_path = env::var(\"RELEGA_DB_PATH\").unwrap_or_else(|_| String::from(\"discord.db\"));\n    let store = relega_sqlite::SqliteStore::open(db_path)?;"
            }
            "omni.db" => {
                "let db_path = env::var(\"RELEGA_DB_PATH\").unwrap_or_else(|_| String::from(\"omni.db\"));\n    let store = relega_sqlite::SqliteStore::open(db_path)?;"
            }
            _ => {
                "let db_path = env::var(\"RELEGA_DB_PATH\").unwrap_or_else(|_| String::from(\"bot.db\"));\n    let store = relega_sqlite::SqliteStore::open(db_path)?;"
            }
        },
        StorageBackend::Postgres => {
            "let url = env::var(\"DATABASE_URL\")?;\n    let store = relega_postgres::PostgresKvStore::connect(url).await?;"
        }
        StorageBackend::Redis => {
            "let url = env::var(\"REDIS_URL\")?;\n    let store = relega_redis::RedisKvStore::connect(url).await?;"
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "self-contained Telegram starter template with storage wiring and restart tests"
)]
fn render_telegram_main(opts: &ProjectOptions, otel_init: &str) -> String {
    let open_store = kv_open_snippet(opts.storage, "bot.db");
    let env_import = if opts.storage == StorageBackend::Memory {
        ""
    } else {
        "use std::env;\n"
    };
    let test_body = match opts.storage {
        StorageBackend::Memory => r#"        let calls = Arc::new(Mutex::new(Vec::new()));
        let store = relega_storage::MemoryStore::default();
        run_ping(store.clone(), Arc::clone(&calls), 1).await;
        run_ping(store, Arc::clone(&calls), 2).await;

        // Restart with a fresh in-memory store: counter resets to 1.
        let restarted = relega_storage::MemoryStore::default();
        run_ping(restarted, Arc::clone(&calls), 3).await;

        let sent = calls.lock().expect("lock").clone();
        assert_eq!(sent.len(), 3);
        assert!(sent[0].contains("Pong #1!"), "reply 1: {}", sent[0]);
        assert!(sent[1].contains("Pong #2!"), "reply 2: {}", sent[1]);
        assert!(sent[2].contains("Pong #1!"), "reply after restart: {}", sent[2]);"#
            .to_owned(),
        StorageBackend::Sqlite => r#"        let db_path = unique_temp_db("tg");
        let _guard = RemoveDbOnDrop(db_path.clone());
        let calls = Arc::new(Mutex::new(Vec::new()));

        {
            let store = relega_sqlite::SqliteStore::open(&db_path).expect("open sqlite");
            run_ping(store.clone(), Arc::clone(&calls), 1).await;
            run_ping(store, Arc::clone(&calls), 2).await;
        }
        assert!(db_path.exists(), "SQLite file must be created on disk");

        // Reopen SQLite after simulated restart: third ping must report 3.
        let restarted = relega_sqlite::SqliteStore::open(&db_path).expect("reopen sqlite");
        run_ping(restarted, Arc::clone(&calls), 3).await;

        let sent = calls.lock().expect("lock").clone();
        assert_eq!(sent.len(), 3);
        assert!(sent[0].contains("Pong #1!"), "reply 1: {}", sent[0]);
        assert!(sent[1].contains("Pong #2!"), "reply 2: {}", sent[1]);
        assert!(sent[2].contains("Pong #3!"), "reply after restart: {}", sent[2]);"#
            .to_owned(),
        StorageBackend::Postgres => r#"        let calls = Arc::new(Mutex::new(Vec::new()));
        if let Ok(url) = std::env::var("DATABASE_URL") {
            let store = relega_postgres::PostgresKvStore::connect(url.clone())
                .await
                .expect("connect postgres");
            let _ = store.delete("tg:pings:42").await;
            run_ping(store.clone(), Arc::clone(&calls), 1).await;
            run_ping(store, Arc::clone(&calls), 2).await;

            let restarted = relega_postgres::PostgresKvStore::connect(url)
                .await
                .expect("reconnect postgres");
            run_ping(restarted.clone(), Arc::clone(&calls), 3).await;
            let _ = restarted.delete("tg:pings:42").await;

            let sent = calls.lock().expect("lock").clone();
            assert_eq!(sent.len(), 3);
            assert!(sent[2].contains("Pong #3!"), "reply after restart: {}", sent[2]);
        } else {
            let store = relega_storage::MemoryStore::default();
            run_ping(store, Arc::clone(&calls), 1).await;
            let sent = calls.lock().expect("lock").clone();
            assert!(sent[0].contains("Pong #1!"), "reply 1: {}", sent[0]);
        }"#
        .to_owned(),
        StorageBackend::Redis => r#"        let calls = Arc::new(Mutex::new(Vec::new()));
        if let Ok(url) = std::env::var("REDIS_URL") {
            let store = relega_redis::RedisKvStore::connect(url.clone())
                .await
                .expect("connect redis");
            let _ = store.delete("tg:pings:42").await;
            run_ping(store.clone(), Arc::clone(&calls), 1).await;
            run_ping(store, Arc::clone(&calls), 2).await;

            let restarted = relega_redis::RedisKvStore::connect(url)
                .await
                .expect("reconnect redis");
            run_ping(restarted.clone(), Arc::clone(&calls), 3).await;
            let _ = restarted.delete("tg:pings:42").await;

            let sent = calls.lock().expect("lock").clone();
            assert_eq!(sent.len(), 3);
            assert!(sent[2].contains("Pong #3!"), "reply after restart: {}", sent[2]);
        } else {
            let store = relega_storage::MemoryStore::default();
            run_ping(store, Arc::clone(&calls), 1).await;
            let sent = calls.lock().expect("lock").clone();
            assert!(sent[0].contains("Pong #1!"), "reply 1: {}", sent[0]);
        }"#
        .to_owned(),
    };
    let sqlite_helpers = if opts.storage == StorageBackend::Sqlite {
        SQLITE_TEST_HELPERS
    } else {
        ""
    };
    format!(
        r##"//! Starter Telegram Bot API 10.5 bot generated by `relega new`.

{env_import}use relega::telegram::client::Transport;
use relega::telegram::prelude::*;
use relega_storage::KeyValueStore;

#[derive(Clone, Debug, Default)]
struct Session {{
    pings: u64,
}}

#[derive(Clone, Debug, BotCommands)]
enum Command {{
    #[command(description = "Show welcome message")]
    Start,
    #[command(description = "Increment and return per-chat counter")]
    Ping,
}}

fn chat_storage_key(chat_id: Option<&ChatId>) -> String {{
    match chat_id {{
        Some(ChatId::Id(id)) => format!("tg:pings:{{id}}"),
        Some(ChatId::Username(name)) => format!("tg:pings:{{name}}"),
        None => String::from("tg:pings:0"),
    }}
}}

async fn next_counter<S: KeyValueStore>(store: &S, key: &str) -> Result<u64, BotError> {{
    let current = match store.get(key).await? {{
        Some(bytes) => String::from_utf8(bytes)?.parse::<u64>()?,
        None => 0,
    }};
    let next = current.saturating_add(1);
    let _ = store.set(key, next.to_string().as_bytes(), None).await?;
    Ok(next)
}}

fn build_router<T, S>(store: S) -> impl Plugin<Session, BotError, Client<T>, Update> + 'static
where
    T: Transport + Clone + Send + Sync + 'static,
    S: KeyValueStore + Clone + Send + Sync + 'static,
{{
    Router::new().on(
        bot_commands::<Command>(),
        move |cmd: Command, State(mut state): State<Session>, ctx: Ctx<Client<T>>| {{
            let store = store.clone();
            async move {{
                match cmd {{
                    Command::Start => {{
                        ctx.answer("Welcome! Send /ping to test persistent counter state.")
                            .await?;
                        Ok(Change::Handled)
                    }}
                    Command::Ping => {{
                        let key = chat_storage_key(ctx.chat_id());
                        let next = next_counter(&store, &key).await?;
                        state.pings = next;
                        ctx.answer(format!("Pong #{{next}}!")).await?;
                        Ok(Change::Set(state))
                    }}
                }}
            }}
        }},
    )
}}

#[tokio::main]
async fn main() -> Result<(), BotError> {{
    tracing_subscriber::fmt::init();
{otel_init}    {open_store}
    let router = build_router(store);

    relega::telegram::polling_from_env_with_session(router, Session::default)?
        .run()
        .await
}}

#[cfg(test)]
mod tests {{
    use std::io;
    use std::sync::{{Arc, Mutex}};

    use serde_json::json;

    use super::*;

    #[derive(Clone)]
    struct MockTransport(Arc<Mutex<Vec<String>>>);

    impl Transport for MockTransport {{
        type Error = io::Error;

        async fn post_json(&self, _method: &'static str, body: Vec<u8>) -> Result<Vec<u8>, io::Error> {{
            self.0
                .lock()
                .expect("lock")
                .push(String::from_utf8_lossy(&body).into_owned());
            Ok(
                br#"{{"ok":true,"result":{{"message_id":1,"date":0,"chat":{{"id":42,"type":"private"}}}}}}"#
                    .to_vec(),
            )
        }}
    }}

    fn ping_update(update_id: i64) -> Update {{
        serde_json::from_value(json!({{
            "update_id": update_id,
            "message": {{
                "message_id": update_id,
                "date": 1_700_000_000_i64,
                "chat": {{ "id": 42_i64, "type": "private" }},
                "from": {{ "id": 7_i64, "is_bot": false, "first_name": "Tester" }},
                "text": "/ping",
                "entities": [{{ "type": "bot_command", "offset": 0, "length": 5 }}]
            }}
        }}))
        .expect("valid update")
    }}

    async fn run_ping<S>(store: S, calls: Arc<Mutex<Vec<String>>>, update_id: i64)
    where
        S: KeyValueStore + Clone + Send + Sync + 'static,
    {{
        let client = Client::new(MockTransport(calls));
        let bot = Bot::new(client).plugin(build_router(store));
        let update = ping_update(update_id);
        let outcome = Program::dispatch(&bot, &Session::default(), &update)
            .await
            .expect("dispatch /ping");
        assert!(matches!(outcome, Change::Set(_)));
    }}
{sqlite_helpers}
    #[tokio::test]
    async fn starter_ping_counter_and_restart_behavior() {{
{test_body}
    }}
}}
"##
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "self-contained Discord starter template with storage wiring, Gateway loop, and restart tests"
)]
fn render_discord_main(opts: &ProjectOptions, otel_init: &str) -> String {
    let open_store = kv_open_snippet(opts.storage, "discord.db");
    let test_body = match opts.storage {
        StorageBackend::Memory => r#"        let sent = Arc::new(Mutex::new(Vec::new()));
        let store = relega_storage::MemoryStore::default();
        dispatch_ping(store.clone(), Arc::clone(&sent), 1).await;
        dispatch_ping(store, Arc::clone(&sent), 2).await;

        let restarted = relega_storage::MemoryStore::default();
        dispatch_ping(restarted, Arc::clone(&sent), 3).await;

        let replies = sent.lock().expect("lock").clone();
        assert_eq!(replies.len(), 3);
        assert!(replies[0].contains("Pong #1!"), "reply 1: {}", replies[0]);
        assert!(replies[1].contains("Pong #2!"), "reply 2: {}", replies[1]);
        assert!(replies[2].contains("Pong #1!"), "reply after restart: {}", replies[2]);"#
            .to_owned(),
        StorageBackend::Sqlite => r#"        let db_path = unique_temp_db("discord");
        let _guard = RemoveDbOnDrop(db_path.clone());
        let sent = Arc::new(Mutex::new(Vec::new()));

        {
            let store = relega_sqlite::SqliteStore::open(&db_path).expect("open sqlite");
            dispatch_ping(store.clone(), Arc::clone(&sent), 1).await;
            dispatch_ping(store, Arc::clone(&sent), 2).await;
        }
        assert!(db_path.exists(), "SQLite file must be created on disk");

        let restarted = relega_sqlite::SqliteStore::open(&db_path).expect("reopen sqlite");
        dispatch_ping(restarted, Arc::clone(&sent), 3).await;

        let replies = sent.lock().expect("lock").clone();
        assert_eq!(replies.len(), 3);
        assert!(replies[0].contains("Pong #1!"), "reply 1: {}", replies[0]);
        assert!(replies[1].contains("Pong #2!"), "reply 2: {}", replies[1]);
        assert!(replies[2].contains("Pong #3!"), "reply after restart: {}", replies[2]);"#
            .to_owned(),
        StorageBackend::Postgres => r#"        let sent = Arc::new(Mutex::new(Vec::new()));
        if let Ok(url) = std::env::var("DATABASE_URL") {
            let store = relega_postgres::PostgresKvStore::connect(url.clone())
                .await
                .expect("connect postgres");
            let _ = store.delete("discord:pings:1001").await;
            dispatch_ping(store.clone(), Arc::clone(&sent), 1).await;
            dispatch_ping(store, Arc::clone(&sent), 2).await;

            let restarted = relega_postgres::PostgresKvStore::connect(url)
                .await
                .expect("reconnect postgres");
            dispatch_ping(restarted.clone(), Arc::clone(&sent), 3).await;
            let _ = restarted.delete("discord:pings:1001").await;

            let replies = sent.lock().expect("lock").clone();
            assert_eq!(replies.len(), 3);
            assert!(replies[2].contains("Pong #3!"), "reply after restart: {}", replies[2]);
        } else {
            let store = relega_storage::MemoryStore::default();
            dispatch_ping(store, Arc::clone(&sent), 1).await;
            let replies = sent.lock().expect("lock").clone();
            assert!(replies[0].contains("Pong #1!"), "reply 1: {}", replies[0]);
        }"#
        .to_owned(),
        StorageBackend::Redis => r#"        let sent = Arc::new(Mutex::new(Vec::new()));
        if let Ok(url) = std::env::var("REDIS_URL") {
            let store = relega_redis::RedisKvStore::connect(url.clone())
                .await
                .expect("connect redis");
            let _ = store.delete("discord:pings:1001").await;
            dispatch_ping(store.clone(), Arc::clone(&sent), 1).await;
            dispatch_ping(store, Arc::clone(&sent), 2).await;

            let restarted = relega_redis::RedisKvStore::connect(url)
                .await
                .expect("reconnect redis");
            dispatch_ping(restarted.clone(), Arc::clone(&sent), 3).await;
            let _ = restarted.delete("discord:pings:1001").await;

            let replies = sent.lock().expect("lock").clone();
            assert_eq!(replies.len(), 3);
            assert!(replies[2].contains("Pong #3!"), "reply after restart: {}", replies[2]);
        } else {
            let store = relega_storage::MemoryStore::default();
            dispatch_ping(store, Arc::clone(&sent), 1).await;
            let replies = sent.lock().expect("lock").clone();
            assert!(replies[0].contains("Pong #1!"), "reply 1: {}", replies[0]);
        }"#
        .to_owned(),
    };
    let sqlite_helpers = if opts.storage == StorageBackend::Sqlite {
        SQLITE_TEST_HELPERS
    } else {
        ""
    };
    format!(
        r#"//! Starter native Discord API v10 bot generated by `relega new`.

use std::env;
use std::error::Error;
use std::sync::Arc;

use relega::discord::prelude::*;
use relega_storage::KeyValueStore;
use tokio::signal;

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

async fn next_ping<S: KeyValueStore>(store: &S, key: &str) -> Result<u64, String> {{
    let current = match store.get(key).await.map_err(|err| err.to_string())? {{
        Some(bytes) => String::from_utf8(bytes)
            .map_err(|err| err.to_string())?
            .parse::<u64>()
            .map_err(|err| err.to_string())?,
        None => 0,
    }};
    let next = current.saturating_add(1);
    let _ = store
        .set(key, next.to_string().as_bytes(), None)
        .await
        .map_err(|err| err.to_string())?;
    Ok(next)
}}

fn build_router<T, S>(store: S) -> Arc<DiscordRouter<T>>
where
    T: Transport + 'static,
    S: KeyValueStore + Clone + Send + Sync + 'static,
{{
    Arc::new(
        DiscordRouter::new()
            .hybrid("!", move |ctx: Arc<HybridCtx<T>>, cmd: BotCmd| {{
                let store = store.clone();
                async move {{
                    match cmd {{
                        BotCmd::Ping => {{
                            let channel = ctx.channel_id().map_or(0, |id| id.get());
                            let key = format!("discord:pings:{{channel}}");
                            match next_ping(&store, &key).await {{
                                Ok(next) => ctx.reply(format!("Pong #{{next}}!")).await?,
                                Err(err) => ctx.reply(format!("Storage error: {{err}}")).await?,
                            }}
                        }}
                        BotCmd::Echo {{ text }} => ctx.reply(text).await?,
                    }}
                    Ok(())
                }}
            }})
            .allow_privileged_intents(GatewayIntents::MESSAGE_CONTENT),
    )
}}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {{
    tracing_subscriber::fmt::init();
{otel_init}    let token = env::var("DISCORD_TOKEN")?;
    let client = Arc::new(discord(token.clone())?);
    let cache = Arc::new(InMemoryCache::with_defaults());
    {open_store}

    let router: Arc<DiscordRouter<ReqwestTransport>> = build_router(store);
    let intents = router.validated_intents()?;
    tracing::info!(
        ?intents,
        commands = router.command_specs().len(),
        "Discord router ready"
    );

    let plan = ShardPlan {{
        url: relega::discord::gateway::DEFAULT_GATEWAY_URL.to_owned(),
        total_shards: 1,
        max_concurrency: 1,
    }};
    let mut group = ShardGroup::spawn(&ShardGroupConfig::new(
        ShardConfig::new(token, intents),
        plan,
    ));

    let ctrl_c = signal::ctrl_c();
    tokio::pin!(ctrl_c);
    loop {{
        tokio::select! {{
            _ = &mut ctrl_c => break,
            item = group.events.recv() => {{
                let Some((_shard, event)) = item else {{
                    break;
                }};
                if let GatewayEvent::Dispatch {{ kind, data, .. }} = event
                    && let Err(err) = router
                        .dispatch_gateway_dispatch(
                            Arc::clone(&client),
                            Arc::clone(&cache),
                            &kind,
                            data,
                        )
                        .await
                {{
                    tracing::warn!(error = %err, "Discord dispatch failed");
                }}
            }}
        }}
    }}
    let _ = group.shutdown().await;
    Ok(())
}}

#[cfg(test)]
mod tests {{
    use std::io;
    use std::sync::{{Arc, Mutex}};

    use relega::discord::client::{{PreparedRequest, RawResponse, RequestBody, Transport}};
    use serde_json::json;

    use super::*;

    #[derive(Clone)]
    struct MockTransport(Arc<Mutex<Vec<String>>>);

    impl Transport for MockTransport {{
        type Error = io::Error;

        async fn send(&self, request: PreparedRequest) -> Result<RawResponse, io::Error> {{
            if let RequestBody::Json(bytes) = request.body {{
                self.0
                    .lock()
                    .expect("lock")
                    .push(String::from_utf8_lossy(&bytes).into_owned());
            }}
            Ok(RawResponse {{
                status: 204,
                body: Vec::new(),
            }})
        }}
    }}

    fn ping_interaction(id: u64) -> InteractionEnvelope {{
        let payload = json!({{
            "id": id.to_string(),
            "application_id": "999999",
            "type": 2,
            "token": format!("tok-{{id}}"),
            "channel_id": "1001",
            "user": {{ "id": "42", "username": "tester" }},
            "data": {{ "id": "10", "name": "ping", "type": 1 }}
        }});
        InteractionEnvelope::from_json(&payload).expect("valid slash interaction")
    }}

    async fn dispatch_ping<S>(store: S, sent: Arc<Mutex<Vec<String>>>, id: u64)
    where
        S: KeyValueStore + Clone + Send + Sync + 'static,
    {{
        let router = build_router(store);
        let client = Arc::new(Client::new(MockTransport(sent)));
        let cache = Arc::new(InMemoryCache::with_defaults());
        let outcome = router
            .dispatch_interaction(client, cache, ping_interaction(id))
            .await
            .expect("dispatch /ping");
        assert_eq!(outcome, RouteOutcome::Handled);
    }}
{sqlite_helpers}
    #[tokio::test]
    async fn starter_slash_ping_and_restart_behavior() {{
{test_body}
    }}
}}
"#
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "self-contained Omni-Channel starter template with OmniRuntime, storage wiring, and restart tests"
)]
fn render_omni_main(opts: &ProjectOptions, otel_init: &str) -> String {
    let open_store = kv_open_snippet(opts.storage, "omni.db");
    let env_import = if opts.storage == StorageBackend::Memory {
        ""
    } else {
        "use std::env;\n"
    };
    let test_body = match opts.storage {
        StorageBackend::Memory => r#"        let peer = ChannelPeer::web("demo-chat", "user-1");
        let rt = build_runtime(relega_storage::MemoryStore::default());
        let t1 = rt
            .dispatch(peer.clone(), OmniEvent::from_text("one"), None)
            .await
            .expect("turn 1");
        let t2 = rt
            .dispatch(peer.clone(), OmniEvent::from_text("two"), None)
            .await
            .expect("turn 2");
        assert_eq!(t1.state.visits, 1);
        assert_eq!(t2.state.visits, 2);

        let restarted = build_runtime(relega_storage::MemoryStore::default());
        let t3 = restarted
            .dispatch(peer, OmniEvent::from_text("three"), None)
            .await
            .expect("turn 3");
        assert_eq!(t3.state.visits, 1);"#
            .to_owned(),
        StorageBackend::Sqlite => r#"        let db_path = unique_temp_db("omni");
        let _guard = RemoveDbOnDrop(db_path.clone());
        let peer = ChannelPeer::web("demo-chat", "user-1");

        {
            let store = relega_sqlite::SqliteStore::open(&db_path).expect("open sqlite");
            let rt = build_runtime(store);
            let t1 = rt
                .dispatch(peer.clone(), OmniEvent::from_text("one"), None)
                .await
                .expect("turn 1");
            let t2 = rt
                .dispatch(peer.clone(), OmniEvent::from_text("two"), None)
                .await
                .expect("turn 2");
            assert_eq!(t1.state.visits, 1);
            assert_eq!(t2.state.visits, 2);
        }
        assert!(db_path.exists(), "SQLite file must be created on disk");

        let reopened = relega_sqlite::SqliteStore::open(&db_path).expect("reopen sqlite");
        let restarted = build_runtime(reopened);
        let t3 = restarted
            .dispatch(peer, OmniEvent::from_text("three"), None)
            .await
            .expect("turn 3");
        assert_eq!(t3.state.visits, 3);"#
            .to_owned(),
        StorageBackend::Postgres => r#"        let peer = ChannelPeer::web("demo-chat", "user-1");
        let key = OmniKey::per_channel(&peer).storage_key();
        if let Ok(url) = std::env::var("DATABASE_URL") {
            let store = relega_postgres::PostgresKvStore::connect(url.clone())
                .await
                .expect("connect postgres");
            let _ = store.delete(&key).await;
            let rt = build_runtime(store);
            let _ = rt.dispatch(peer.clone(), OmniEvent::from_text("one"), None).await.expect("t1");
            let _ = rt.dispatch(peer.clone(), OmniEvent::from_text("two"), None).await.expect("t2");

            let reopened = relega_postgres::PostgresKvStore::connect(url)
                .await
                .expect("reconnect postgres");
            let restarted = build_runtime(reopened.clone());
            let t3 = restarted.dispatch(peer, OmniEvent::from_text("three"), None).await.expect("t3");
            let _ = reopened.delete(&key).await;
            assert_eq!(t3.state.visits, 3);
        } else {
            let rt = build_runtime(relega_storage::MemoryStore::default());
            let t1 = rt.dispatch(peer, OmniEvent::from_text("one"), None).await.expect("t1");
            assert_eq!(t1.state.visits, 1);
        }"#
        .to_owned(),
        StorageBackend::Redis => r#"        let peer = ChannelPeer::web("demo-chat", "user-1");
        let key = OmniKey::per_channel(&peer).storage_key();
        if let Ok(url) = std::env::var("REDIS_URL") {
            let store = relega_redis::RedisKvStore::connect(url.clone())
                .await
                .expect("connect redis");
            let _ = store.delete(&key).await;
            let rt = build_runtime(store);
            let _ = rt.dispatch(peer.clone(), OmniEvent::from_text("one"), None).await.expect("t1");
            let _ = rt.dispatch(peer.clone(), OmniEvent::from_text("two"), None).await.expect("t2");

            let reopened = relega_redis::RedisKvStore::connect(url)
                .await
                .expect("reconnect redis");
            let restarted = build_runtime(reopened.clone());
            let t3 = restarted.dispatch(peer, OmniEvent::from_text("three"), None).await.expect("t3");
            let _ = reopened.delete(&key).await;
            assert_eq!(t3.state.visits, 3);
        } else {
            let rt = build_runtime(relega_storage::MemoryStore::default());
            let t1 = rt.dispatch(peer, OmniEvent::from_text("one"), None).await.expect("t1");
            assert_eq!(t1.state.visits, 1);
        }"#
        .to_owned(),
    };
    let sqlite_helpers = if opts.storage == StorageBackend::Sqlite {
        SQLITE_TEST_HELPERS
    } else {
        ""
    };
    format!(
        r#"//! Starter Omni-Channel shared actor generated by `relega new`.

{env_import}use std::error::Error;
use std::sync::Arc;

use relega::omni::prelude::*;
use relega_storage::KeyValueStore;
use serde::{{Deserialize, Serialize}};

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Profile {{
    visits: u64,
}}

struct Echo;

impl OmniActor for Echo {{
    type State = Profile;
    type Deps = ();

    fn deps(&self) -> Arc<()> {{
        Arc::new(())
    }}

    async fn handle(&self, state: &mut Profile, ctx: &OmniCtx, event: OmniEvent) {{
        if let OmniEvent::Text {{ text }} = event {{
            state.visits = state.visits.saturating_add(1);
            ctx.reply(format!("[visit #{{}}] {{text}}", state.visits));
        }}
    }}
}}

fn build_runtime<S: KeyValueStore + Clone>(store: S) -> OmniRuntime<Echo, S> {{
    OmniRuntime::new(Echo, store)
}}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {{
    tracing_subscriber::fmt::init();
{otel_init}    {open_store}
    let runtime = build_runtime(store);

    // Run one local turn with zero external API keys required.
    let peer = ChannelPeer::web("demo-chat", "user-1");
    let turn = runtime
        .dispatch(peer, OmniEvent::from_text("Hello"), None)
        .await?;
    tracing::info!(
        visits = turn.state.visits,
        replies = turn.replies.len(),
        "OmniRuntime local turn complete"
    );
    Ok(())
}}

#[cfg(test)]
mod tests {{
    use super::*;
{sqlite_helpers}
    #[tokio::test]
    async fn starter_omni_runtime_and_restart_behavior() {{
{test_body}
    }}
}}
"#
    )
}

#[expect(
    clippy::too_many_lines,
    reason = "self-contained Durable AI Agent starter template with zero-key local fallback and durable restart tests"
)]
fn render_agent_main(opts: &ProjectOptions, otel_init: &str) -> String {
    let host_expr = match opts.storage {
        StorageBackend::Memory => "relega_storage::MemoryDurableHost::default()",
        StorageBackend::Sqlite => {
            "relega_sqlite::SqliteDurableHost::open(env::var(\"RELEGA_DB_PATH\").unwrap_or_else(|_| String::from(\"agent.db\")))?"
        }
        StorageBackend::Postgres => {
            "relega_postgres::PostgresDurableHost::connect(env::var(\"DATABASE_URL\")?).await?"
        }
        StorageBackend::Redis => {
            "relega_redis::RedisDurableHost::connect(env::var(\"REDIS_URL\")?).await?"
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
    let test_body = match opts.storage {
        StorageBackend::Memory => r#"        let calls = Arc::new(AtomicUsize::new(0));
        let provider = Arc::new(StarterProvider::Local(LocalDemoProvider {
            calls: Arc::clone(&calls),
        }));
        let peer = ChannelPeer::web("demo-chat", "user-1");
        let key = OmniKey::per_channel(&peer);

        let runner = build_runner("starter-agent", "local-demo", Arc::clone(&provider), relega_storage::MemoryDurableHost::default());
        let first = runner
            .start_or_resume("run-1", &key, peer.clone(), "hello", None)
            .await
            .expect("first run");
        assert!(matches!(first, AgentTurnOutcome::Completed { .. }));
        assert_eq!(calls.load(Ordering::SeqCst), 1);

        // Fresh in-memory host does not retain prior run after restart.
        let restarted = build_runner("starter-agent", "local-demo", provider, relega_storage::MemoryDurableHost::default());
        assert!(DurableHost::actor(restarted.host(), "agent:run-1").await.expect("actor lookup").is_none());"#
            .to_owned(),
        StorageBackend::Sqlite => r#"        let db_path = unique_temp_db("agent");
        let _guard = RemoveDbOnDrop(db_path.clone());
        let calls = Arc::new(AtomicUsize::new(0));
        let provider = Arc::new(StarterProvider::Local(LocalDemoProvider {
            calls: Arc::clone(&calls),
        }));
        let peer = ChannelPeer::web("demo-chat", "user-1");
        let key = OmniKey::per_channel(&peer);

        {
            let host = relega_sqlite::SqliteDurableHost::open(&db_path).expect("open sqlite");
            let runner = build_runner("starter-agent", "local-demo", Arc::clone(&provider), host);
            let first = runner
                .start_or_resume("run-1", &key, peer.clone(), "hello", None)
                .await
                .expect("first run");
            assert!(matches!(first, AgentTurnOutcome::Completed { .. }));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        }
        assert!(db_path.exists(), "SQLite file must be created on disk");

        // Reopen SQLite after simulated restart: durable state exists and resume replays with 0 extra LLM calls.
        let host = relega_sqlite::SqliteDurableHost::open(&db_path).expect("reopen sqlite");
        let restarted = build_runner("starter-agent", "local-demo", provider, host);
        assert!(DurableHost::actor(restarted.host(), "agent:run-1").await.expect("actor lookup").is_some());
        let resumed = restarted
            .start_or_resume("run-1", &key, peer, "hello", None)
            .await
            .expect("resume run");
        assert!(matches!(resumed, AgentTurnOutcome::Completed { .. }));
        assert_eq!(calls.load(Ordering::SeqCst), 1);"#
            .to_owned(),
        StorageBackend::Postgres => r#"        let calls = Arc::new(AtomicUsize::new(0));
        let provider = Arc::new(StarterProvider::Local(LocalDemoProvider {
            calls: Arc::clone(&calls),
        }));
        let peer = ChannelPeer::web("demo-chat", "user-1");
        let key = OmniKey::per_channel(&peer);
        let run_id = format!("pg-starter-{}", std::process::id());

        if let Ok(url) = std::env::var("DATABASE_URL") {
            let host = relega_postgres::PostgresDurableHost::connect(url.clone())
                .await
                .expect("connect postgres");
            let runner = build_runner("starter-agent", "local-demo", Arc::clone(&provider), host);
            let first = runner
                .start_or_resume(&run_id, &key, peer.clone(), "hello", None)
                .await
                .expect("first run");
            assert!(matches!(first, AgentTurnOutcome::Completed { .. }));

            let reopened = relega_postgres::PostgresDurableHost::connect(url)
                .await
                .expect("reconnect postgres");
            let restarted = build_runner("starter-agent", "local-demo", provider, reopened);
            assert!(DurableHost::actor(restarted.host(), &format!("agent:{run_id}")).await.expect("actor").is_some());
            let resumed = restarted
                .start_or_resume(&run_id, &key, peer, "hello", None)
                .await
                .expect("resume run");
            assert!(matches!(resumed, AgentTurnOutcome::Completed { .. }));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        } else {
            let runner = build_runner("starter-agent", "local-demo", provider, relega_storage::MemoryDurableHost::default());
            let first = runner
                .start_or_resume(&run_id, &key, peer, "hello", None)
                .await
                .expect("first run");
            assert!(matches!(first, AgentTurnOutcome::Completed { .. }));
        }"#
        .to_owned(),
        StorageBackend::Redis => r#"        let calls = Arc::new(AtomicUsize::new(0));
        let provider = Arc::new(StarterProvider::Local(LocalDemoProvider {
            calls: Arc::clone(&calls),
        }));
        let peer = ChannelPeer::web("demo-chat", "user-1");
        let key = OmniKey::per_channel(&peer);
        let run_id = format!("redis-starter-{}", std::process::id());

        if let Ok(url) = std::env::var("REDIS_URL") {
            let host = relega_redis::RedisDurableHost::connect(url.clone())
                .await
                .expect("connect redis");
            let runner = build_runner("starter-agent", "local-demo", Arc::clone(&provider), host);
            let first = runner
                .start_or_resume(&run_id, &key, peer.clone(), "hello", None)
                .await
                .expect("first run");
            assert!(matches!(first, AgentTurnOutcome::Completed { .. }));

            let reopened = relega_redis::RedisDurableHost::connect(url)
                .await
                .expect("reconnect redis");
            let restarted = build_runner("starter-agent", "local-demo", provider, reopened);
            assert!(DurableHost::actor(restarted.host(), &format!("agent:{run_id}")).await.expect("actor").is_some());
            let resumed = restarted
                .start_or_resume(&run_id, &key, peer, "hello", None)
                .await
                .expect("resume run");
            assert!(matches!(resumed, AgentTurnOutcome::Completed { .. }));
            assert_eq!(calls.load(Ordering::SeqCst), 1);
        } else {
            let runner = build_runner("starter-agent", "local-demo", provider, relega_storage::MemoryDurableHost::default());
            let first = runner
                .start_or_resume(&run_id, &key, peer, "hello", None)
                .await
                .expect("first run");
            assert!(matches!(first, AgentTurnOutcome::Completed { .. }));
        }"#
        .to_owned(),
    };
    let sqlite_helpers = if opts.storage == StorageBackend::Sqlite {
        SQLITE_TEST_HELPERS
    } else {
        ""
    };
    format!(
        r#"//! Starter Durable AI Agent generated by `relega new`.

use std::env;
use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{{AtomicUsize, Ordering}};

use relega::agent::{{
    AgentConfig, DurableAgentRunner, GuardrailPipeline, LlmFuture, LlmProvider,
    LlmRequest, LlmResponse, OpenAiCompatProvider, PiiRedactionGuardrail,
    PromptInjectionGuardrail, ProviderError, TokenUsage, ToolRegistry,
}};
use relega::omni::{{ChannelPeer, OmniKey}};
use relega_storage::DurableHost;

/// Local zero-key fallback provider used when `OPENAI_API_KEY` is not set.
struct LocalDemoProvider {{
    calls: Arc<AtomicUsize>,
}}

impl LlmProvider for LocalDemoProvider {{
    fn provider_name(&self) -> &'static str {{
        "local-demo"
    }}

    fn complete(&self, request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {{
        let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
        let prompt = request
            .messages
            .last()
            .map_or_else(String::new, |msg| msg.text_content());
        Box::pin(async move {{
            Ok(LlmResponse {{
                content: Some(format!("[local-demo #{{call}}] Echo: {{prompt}}")),
                reasoning: Vec::new(),
                tool_calls: Vec::new(),
                usage: TokenUsage::default(),
                finish_reason: Some(String::from("stop")),
            }})
        }})
    }}
}}

enum StarterProvider {{
    OpenAi(OpenAiCompatProvider),
    Local(LocalDemoProvider),
}}

impl LlmProvider for StarterProvider {{
    fn provider_name(&self) -> &'static str {{
        match self {{
            Self::OpenAi(inner) => inner.provider_name(),
            Self::Local(inner) => inner.provider_name(),
        }}
    }}

    fn complete(&self, request: LlmRequest) -> LlmFuture<'_, Result<LlmResponse, ProviderError>> {{
        match self {{
            Self::OpenAi(inner) => inner.complete(request),
            Self::Local(inner) => inner.complete(request),
        }}
    }}
}}

fn build_runner<H: DurableHost>(
    name: &str,
    model: &str,
    provider: Arc<StarterProvider>,
    host: H,
) -> DurableAgentRunner<StarterProvider, H> {{
    let guardrails = GuardrailPipeline::new()
        .with_input(PromptInjectionGuardrail::new())
        .with_output(PiiRedactionGuardrail::new());

    DurableAgentRunner::new(AgentConfig::new(name, model), provider, ToolRegistry::new(), host)
        .with_guardrails(guardrails)
}}

#[tokio::main]
async fn main() -> Result<(), Box<dyn Error>> {{
    tracing_subscriber::fmt::init();
{otel_init}{mcp_note}{voice_note}    let model = env::var("LLM_MODEL").unwrap_or_else(|_| String::from("gpt-4o-mini"));
    let provider = match env::var("OPENAI_API_KEY") {{
        Ok(api_key) if !api_key.trim().is_empty() => Arc::new(StarterProvider::OpenAi(
            OpenAiCompatProvider::new("https://api.openai.com/v1", Some(api_key)),
        )),
        _ => {{
            tracing::info!("OPENAI_API_KEY unset; running in zero-key local demo mode");
            Arc::new(StarterProvider::Local(LocalDemoProvider {{
                calls: Arc::new(AtomicUsize::new(0)),
            }}))
        }}
    }};
    let host = {host_expr};
    let runner = build_runner("{name}", &model, provider, host);

    let peer = ChannelPeer::web("demo-chat", "user-1");
    let key = OmniKey::per_channel(&peer);
    let outcome = runner
        .start_or_resume("demo-run-1", &key, peer, "Hello from Relega!", None)
        .await?;
    tracing::info!(actor = %key.storage_key(), ?outcome, "DurableAgentRunner turn complete");
    Ok(())
}}

#[cfg(test)]
mod tests {{
    use relega::agent::AgentTurnOutcome;

    use super::*;
{sqlite_helpers}
    #[tokio::test]
    async fn starter_agent_durable_run_and_restart_behavior() {{
{test_body}
    }}
}}
"#,
        name = opts.name
    )
}

const SQLITE_TEST_HELPERS: &str = r#"
    fn unique_temp_db(tag: &str) -> std::path::PathBuf {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        std::env::temp_dir().join(format!(
            "relega-starter-{tag}-{}-{nanos}.db",
            std::process::id()
        ))
    }

    struct RemoveDbOnDrop(std::path::PathBuf);

    impl Drop for RemoveDbOnDrop {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
            let _ = std::fs::remove_file(format!("{}-wal", self.0.display()));
            let _ = std::fs::remove_file(format!("{}-shm", self.0.display()));
        }
    }
"#;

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
