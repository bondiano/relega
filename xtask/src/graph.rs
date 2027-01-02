//! Layered workspace dependency and binary-target enforcement.
//!
//! Checks normal, dev, build, optional, and renamed (`alias = { package = "..." }`)
//! edges using Cargo metadata's canonical package names.

use std::collections::BTreeSet;

use miette::{IntoDiagnostic, Result, WrapErr, bail};
use serde::Deserialize;

use crate::command;

#[derive(Deserialize)]
struct Metadata {
    packages: Vec<Package>,
}

#[derive(Deserialize)]
struct Package {
    name: String,
    dependencies: Vec<Dependency>,
    #[serde(default)]
    targets: Vec<Target>,
}

#[derive(Deserialize)]
struct Target {
    name: String,
    kind: Vec<String>,
}

#[derive(Deserialize)]
struct Dependency {
    // Cargo reports the package's original name here, not its local alias.
    name: String,
    kind: Option<String>,
    #[serde(default)]
    optional: bool,
}

/// Runtime external crates permitted inside `relega-telegram-types` (pure data & serde model).
const ALLOWED_TYPES_RUNTIME_DEPS: &[&str] = &["serde", "serde_json"];

/// The standalone JSON client stays independent of bot state and concrete transports.
const ALLOWED_CLIENT_RUNTIME_DEPS: &[&str] = &["serde", "serde_json", "thiserror"];

/// Runtime external crates permitted inside `relega-core` (transport- and storage-agnostic core).
const ALLOWED_CORE_RUNTIME_DEPS: &[&str] = &[
    "cbor4ii",
    "dynosaur",
    "miette",
    "regex",
    "secrecy",
    "serde",
    "serde_json",
    "subtle",
    "thiserror",
    "tracing",
];

#[expect(
    clippy::too_many_lines,
    reason = "declarative table of workspace packages and build profiles verified via cargo tree"
)]
pub(super) fn check() -> Result<()> {
    let output = command()
        .args(["metadata", "--format-version", "1", "--no-deps", "--locked"])
        .output()
        .into_diagnostic()
        .wrap_err("failed to execute cargo metadata")?;
    if !output.status.success() {
        bail!("{}", String::from_utf8_lossy(&output.stderr));
    }
    let metadata: Metadata = serde_json::from_slice(&output.stdout)
        .into_diagnostic()
        .wrap_err("failed to parse cargo metadata JSON")?;
    for line in inspect(&metadata)? {
        println!("{line}");
    }
    // Resolve each consumer separately, so a sibling's enabled features cannot mask a leak.
    let minimal = &["--no-default-features"][..];
    let telegram_only = &["--no-default-features", "--features", "telegram"][..];
    let web_only = &["--no-default-features", "--features", "web"][..];
    let dialog_only = &["--no-default-features", "--features", "dialog"][..];
    let i18n_only = &["--no-default-features", "--features", "i18n"][..];
    let webapp_only = &["--no-default-features", "--features", "webapp"][..];
    let regex_only = &["--no-default-features", "--features", "regex"][..];
    let testing_dialog = &["--features", "dialog"][..];
    let tokio_only = &["--no-default-features", "--features", "tokio"][..];
    let ureq_only = &["--no-default-features", "--features", "ureq"][..];
    let discord_only = &["--no-default-features", "--features", "discord"][..];
    let axum_discord = &["--no-default-features", "--features", "discord"][..];
    for (package, flags, build) in [
        ("relega", minimal, Build::Actors),
        ("relega", telegram_only, Build::Portable),
        ("relega", discord_only, Build::DiscordRuntime),
        ("relega", web_only, Build::WebChat),
        ("relega", dialog_only, Build::Portable),
        ("relega", i18n_only, Build::Portable),
        ("relega", webapp_only, Build::WebApp),
        ("relega", regex_only, Build::Portable),
        ("relega-telegram-webapp", &[], Build::WebApp),
        ("relega-telegram-client", &[], Build::Portable),
        ("relega-discord-types", &[], Build::DiscordPortable),
        ("relega-discord-client", &[], Build::DiscordPortable),
        ("relega-discord-ratelimit", &[], Build::DiscordPortable),
        ("relega-discord-cache", &[], Build::DiscordPortable),
        ("relega-discord-activities", &[], Build::DiscordPortable),
        ("relega-discord-voice", minimal, Build::DiscordPortable),
        ("relega-discord-voice", &[], Build::DiscordRuntime),
        ("relega-cluster-discord", &[], Build::DiscordRuntime),
        ("relega-discord-ureq", &[], Build::DiscordBlocking),
        ("relega-discord-reqwest", &[], Build::DiscordRuntime),
        ("relega-discord-gateway", &[], Build::DiscordRuntime),
        ("relega-discord", &[], Build::DiscordRuntime),
        ("relega-axum", axum_discord, Build::DiscordAxum),
        ("relega-cluster", &[], Build::Portable),
        ("relega-core", &[], Build::Portable),
        ("relega-testing", &[], Build::Portable),
        ("relega-testing", testing_dialog, Build::Portable),
        ("relega-core", minimal, Build::Actors),
        ("relega-i18n", &[], Build::Actors),
        ("relega-device", &[], Build::Actors),
        ("relega-storage", &[], Build::Storage),
        ("relega-flow", &[], Build::Storage),
        ("relega-sqlite", &[], Build::Storage),
        ("relega-postgres", &[], Build::PostgresBackend),
        ("relega-redis", &[], Build::RedisBackend),
        ("relega-cluster-net", &[], Build::ClusterNet),
        ("relega-cluster-store", &[], Build::ClusterStore),
        ("relega-cluster-archive-s3", &[], Build::ClusterArchiveS3),
        ("relega-cluster-telegram", &[], Build::ClusterTelegram),
        ("relega-room", minimal, Build::Actors),
        ("relega-tokio", minimal, Build::ActorRuntime),
        ("relega-inspect-wire", minimal, Build::InspectWire),
        ("relega-inspect-wire", &[], Build::InspectWire),
        ("relega-inspect", &[], Build::Inspect),
        ("relega-observer", minimal, Build::ObserverCore),
        ("relega-observer", &[], Build::Observer),
        ("relega-observer-wasm", &[], Build::ObserverWasm),
        ("relega-webchat", &[], Build::WebChat),
        ("relega-webrooms", &[], Build::WebChat),
        ("relega-discord-example", &[], Build::Discord),
        ("relega", &[], Build::DefaultFacade),
        ("relega", tokio_only, Build::Runtime),
        ("relega-tokio", &[], Build::Runtime),
        ("relega-axum", &[], Build::Axum),
        ("relega", ureq_only, Build::Blocking),
        ("relega-telegram-ureq", &[], Build::Blocking),
        ("relega-agent", &[], Build::Agent),
        ("relega-a2a", &[], Build::A2a),
        ("relega-mcp", &[], Build::Mcp),
        ("relega-otel", &[], Build::Otel),
        ("relega-voice", &[], Build::Voice),
        ("relega-slack", &[], Build::Slack),
        ("relega-sandbox", &[], Build::Sandbox),
    ] {
        let mut tree = command();
        tree.args([
            "tree",
            "--locked",
            "-p",
            package,
            "--edges",
            "normal,build",
            "--prefix",
            "none",
        ]);
        let output = tree
            .args(flags)
            .output()
            .into_diagnostic()
            .wrap_err("failed to execute cargo tree")?;
        if !output.status.success() {
            bail!("{}", String::from_utf8_lossy(&output.stderr));
        }
        check_tree(package, build, &String::from_utf8_lossy(&output.stdout))?;
    }
    Ok(())
}

#[derive(Clone, Copy, Debug)]
enum Build {
    Actors,
    Storage,
    PostgresBackend,
    RedisBackend,
    ClusterNet,
    ClusterStore,
    ClusterArchiveS3,
    ClusterTelegram,
    ActorRuntime,
    InspectWire,
    Inspect,
    ObserverCore,
    Observer,
    ObserverWasm,
    WebChat,
    Discord,
    DiscordPortable,
    DiscordBlocking,
    DiscordRuntime,
    DiscordAxum,
    Portable,
    WebApp,
    DefaultFacade,
    Runtime,
    Axum,
    Blocking,
    Agent,
    A2a,
    Mcp,
    Otel,
    Voice,
    Slack,
    Sandbox,
}

#[expect(
    clippy::too_many_lines,
    reason = "centralized transitive dependency isolation checks across every build profile"
)]
fn check_tree(package: &str, build: Build, tree: &str) -> Result<()> {
    let names: BTreeSet<_> = tree
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    if matches!(
        build,
        Build::Actors
            | Build::Storage
            | Build::PostgresBackend
            | Build::RedisBackend
            | Build::ClusterNet
            | Build::ClusterStore
            | Build::ClusterArchiveS3
            | Build::ActorRuntime
            | Build::InspectWire
            | Build::Inspect
            | Build::ObserverCore
            | Build::Observer
            | Build::ObserverWasm
            | Build::WebChat
            | Build::Discord
            | Build::DiscordPortable
            | Build::DiscordBlocking
            | Build::DiscordRuntime
            | Build::DiscordAxum
            | Build::Agent
            | Build::A2a
            | Build::Mcp
            | Build::Otel
            | Build::Voice
            | Build::Slack
            | Build::Sandbox
    ) {
        for name in [
            "relega",
            "relega-telegram-client",
            "relega-telegram-types",
            "relega-testing",
        ] {
            if name != package && names.contains(name) {
                bail!("Telegram dependency in {build:?} build: {package} -> {name}");
            }
        }
        if !matches!(
            build,
            Build::Storage
                | Build::PostgresBackend
                | Build::RedisBackend
                | Build::ClusterNet
                | Build::InspectWire
                | Build::DiscordPortable
                | Build::DiscordBlocking
                | Build::DiscordRuntime
                | Build::DiscordAxum
                | Build::Slack
                | Build::Sandbox
        ) && !names.contains("relega-core")
        {
            bail!("{package}: missing relega-core");
        }
    }
    if !matches!(
        build,
        Build::Discord
            | Build::DiscordPortable
            | Build::DiscordBlocking
            | Build::DiscordRuntime
            | Build::DiscordAxum
            | Build::Agent
            | Build::A2a
            | Build::Mcp
            | Build::Otel
            | Build::Voice
            | Build::Slack
            | Build::Sandbox
    ) {
        for name in [
            "relega-discord-types",
            "relega-discord-client",
            "relega-discord-ratelimit",
            "relega-discord-http",
            "relega-discord-reqwest",
            "relega-discord-ureq",
            "relega-discord-gateway",
            "relega-discord-cache",
            "relega-discord",
        ] {
            if names.contains(name) {
                bail!("Discord dependency in {build:?} build: {package} -> {name}");
            }
        }
    }
    if matches!(build, Build::DiscordBlocking)
        && !(names.contains("relega-discord-ureq") && names.contains("ureq"))
    {
        bail!("{package}: Discord blocking build must enable relega-discord-ureq and ureq");
    }
    if matches!(
        build,
        Build::Runtime
            | Build::ActorRuntime
            | Build::Inspect
            | Build::Observer
            | Build::WebChat
            | Build::Discord
            | Build::Axum
    ) && !names.contains("relega-tokio")
    {
        bail!("{package}: the tokio feature must enable relega-tokio");
    }
    if matches!(build, Build::Blocking)
        && !(names.contains("relega-telegram-ureq") && names.contains("ureq"))
    {
        bail!("{package}: the ureq feature must enable relega-telegram-ureq and ureq");
    }
    for &name in forbidden_transitive(build) {
        if names.contains(name) {
            bail!("forbidden transitive dependency in {build:?} build: {package} -> {name}");
        }
    }
    if !matches!(build, Build::PostgresBackend) {
        for name in ["relega-postgres", "tokio-postgres"] {
            if names.contains(name) {
                bail!(
                    "external PostgreSQL backend driver leaked into {build:?} build: {package} -> {name}"
                );
            }
        }
    }
    if !matches!(build, Build::RedisBackend) {
        for name in ["relega-redis", "redis"] {
            if names.contains(name) {
                bail!(
                    "external Redis backend driver leaked into {build:?} build: {package} -> {name}"
                );
            }
        }
    }
    if !matches!(build, Build::ClusterTelegram) && names.contains("relega-cluster-telegram") {
        bail!(
            "cluster Telegram bridge leaked into {build:?} build: {package} -> relega-cluster-telegram"
        );
    }
    if !matches!(build, Build::ClusterStore | Build::ClusterArchiveS3) {
        for name in ["relega-cluster-store", "redb"] {
            if names.contains(name) {
                bail!("cluster store / redb leaked into {build:?} build: {package} -> {name}");
            }
        }
    }
    if !matches!(build, Build::ClusterArchiveS3) && names.contains("relega-cluster-archive-s3") {
        bail!(
            "S3 archive crate leaked into {build:?} build: {package} -> relega-cluster-archive-s3"
        );
    }
    if !matches!(build, Build::WebApp) && names.contains("relega-telegram-webapp") {
        bail!(
            "Mini App verification crate leaked into {build:?} build: {package} -> relega-telegram-webapp"
        );
    }
    if !matches!(build, Build::Otel) {
        for name in [
            "relega-otel",
            "opentelemetry",
            "opentelemetry_sdk",
            "opentelemetry-otlp",
            "tracing-opentelemetry",
        ] {
            if names.contains(name) {
                bail!(
                    "opt-in OpenTelemetry crate leaked into {build:?} build: {package} -> {name}"
                );
            }
        }
    }
    if !matches!(build, Build::Agent | Build::A2a | Build::Mcp | Build::Voice) {
        for name in ["relega-agent", "rig-core"] {
            if names.contains(name) {
                bail!("opt-in agent crate leaked into {build:?} build: {package} -> {name}");
            }
        }
    }
    if !matches!(build, Build::Voice) {
        for name in ["relega-voice", "str0m", "opus-pure"] {
            if names.contains(name) {
                bail!("opt-in voice crate leaked into {build:?} build: {package} -> {name}");
            }
        }
    }
    if !matches!(build, Build::A2a) && names.contains("relega-a2a") {
        bail!("opt-in A2A crate leaked into {build:?} build: {package} -> relega-a2a");
    }
    if !matches!(build, Build::Mcp) {
        for name in ["relega-mcp", "rmcp"] {
            if names.contains(name) {
                bail!("opt-in MCP crate leaked into {build:?} build: {package} -> {name}");
            }
        }
    }
    if !matches!(build, Build::Slack) && names.contains("relega-slack") {
        bail!("opt-in Slack crate leaked into {build:?} build: {package} -> relega-slack");
    }
    if !matches!(build, Build::Sandbox) {
        for name in ["relega-sandbox", "wasmtime", "wasmtime-wasi"] {
            if names.contains(name) {
                bail!("opt-in sandbox crate leaked into {build:?} build: {package} -> {name}");
            }
        }
    }
    if names.contains("openmls") {
        bail!("opt-in DAVE MLS crate leaked into default {build:?} build: {package} -> openmls");
    }
    if names.contains("metrics") {
        bail!("opt-in metrics crate leaked into default {build:?} build: {package} -> metrics");
    }
    if names.contains("fluent-bundle") {
        bail!(
            "opt-in fluent-bundle crate leaked into default {build:?} build: {package} -> fluent-bundle"
        );
    }
    if package == "relega-tokio" && names.contains("relega-storage") {
        bail!("opt-in relega-storage leaked into default relega-tokio build");
    }
    Ok(())
}

const FORBIDDEN_RUNTIME_HTTP: &[&str] = &[
    "relega-telegram-http",
    "relega-telegram-ureq",
    "ureq",
    "relega-telegram-reqwest",
    "reqwest",
    "hyper",
    "axum",
    "relega-axum",
];

#[expect(
    clippy::too_many_lines,
    reason = "declarative table of forbidden transitive dependencies per build profile"
)]
fn forbidden_transitive(build: Build) -> &'static [&'static str] {
    match build {
        Build::Actors | Build::Portable | Build::WebApp | Build::DiscordPortable => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "reqwest",
            "hyper",
            "axum",
            "tokio-tungstenite",
            "relega-tokio",
            "tokio",
            "rusqlite",
        ],
        Build::Storage => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "reqwest",
            "hyper",
            "axum",
            "tokio-tungstenite",
            "relega-tokio",
            "tokio",
        ],
        Build::PostgresBackend | Build::RedisBackend => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "reqwest",
            "hyper",
            "axum",
            "tokio-tungstenite",
            "relega-tokio",
            "rusqlite",
        ],
        Build::ClusterNet | Build::ClusterStore => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "reqwest",
            "hyper",
            "axum",
            "tokio-tungstenite",
            "rusqlite",
        ],
        Build::ClusterArchiveS3 => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "axum",
            "relega-axum",
            "tokio-tungstenite",
            "rusqlite",
            "relega-sqlite",
            "relega-inspect",
        ],
        Build::ClusterTelegram => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "reqwest",
            "hyper",
            "axum",
            "relega-axum",
            "tokio-tungstenite",
            "rusqlite",
        ],
        Build::WebChat | Build::Discord => forbidden_example_transitive(build),
        Build::DiscordBlocking => &[
            "relega-discord-reqwest",
            "relega-telegram-reqwest",
            "reqwest",
            "hyper",
            "axum",
            "relega-axum",
            "tokio-tungstenite",
            "relega-tokio",
            "tokio",
            "rusqlite",
        ],
        Build::DiscordRuntime => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "relega-discord-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "axum",
            "relega-axum",
            "rusqlite",
            "relega-sqlite",
        ],
        Build::DiscordAxum => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "relega-discord-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "relega-discord-reqwest",
            "reqwest",
            "rusqlite",
            "relega-sqlite",
        ],
        Build::ActorRuntime | Build::Runtime => FORBIDDEN_RUNTIME_HTTP,
        Build::InspectWire | Build::ObserverCore | Build::ObserverWasm => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "reqwest",
            "hyper",
            "axum",
            "tokio",
            "relega-tokio",
            "relega-cluster-net",
            "rustls",
            "crossterm",
            "rusqlite",
            "relega-sqlite",
        ],
        Build::Inspect | Build::Observer | Build::Axum => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "reqwest",
            "rusqlite",
            "relega-sqlite",
        ],
        Build::Blocking => &[
            "relega-telegram-reqwest",
            "reqwest",
            "hyper",
            "axum",
            "relega-axum",
            "tokio-tungstenite",
            "relega-tokio",
            "tokio",
        ],
        // The default HTTP adapter uses Tokio, but the actor driver and webhook adapter are opt-in.
        Build::DefaultFacade => &[
            "relega-tokio",
            "relega-axum",
            "axum",
            "relega-telegram-ureq",
            "ureq",
        ],
        Build::Agent => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "reqwest",
            "rig-core",
            "axum",
            "relega-axum",
            "rusqlite",
            "relega-sqlite",
            "relega-inspect",
        ],
        Build::Mcp | Build::A2a | Build::Voice => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "rig-core",
            "rusqlite",
            "relega-sqlite",
            "relega-inspect",
        ],
        Build::Otel => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "axum",
            "relega-axum",
            "rusqlite",
            "relega-sqlite",
            "relega-tokio",
            "relega-inspect",
        ],
        Build::Slack | Build::Sandbox => &[
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "reqwest",
            "axum",
            "relega-axum",
            "rusqlite",
            "relega-sqlite",
            "relega-tokio",
            "tokio",
            "relega-inspect",
            "wasmtime",
        ],
    }
}

fn forbidden_example_transitive(build: Build) -> &'static [&'static str] {
    match build {
        Build::WebChat => &[
            "relega-telegram-http",
            "relega-telegram-reqwest",
            "relega-telegram-ureq",
            "reqwest",
            "ureq",
            "relega-sqlite",
            "rusqlite",
        ],
        Build::Discord => &[
            "relega-telegram-http",
            "relega-telegram-reqwest",
            "relega-telegram-ureq",
            "ureq",
            "relega-sqlite",
            "relega-storage",
            "rusqlite",
            "twilight-gateway",
            "twilight-http",
            "twilight-model",
        ],
        _ => &[],
    }
}

fn check_binary_targets(from: &str, targets: &[Target], errors: &mut Vec<String>) {
    let allowed_bins: &[&str] = match from {
        "xtask" => &["xtask"],
        "relega-webchat" => &["relega-webchat"],
        "relega-webrooms" => &["relega-webrooms"],
        "relega-agent-example" => &["relega-agent-example"],
        "relega-discord-example" => &["relega-discord-example"],
        "relega-omnichannel-example" => &["relega-omnichannel-example"],
        "relega-group" => &["relega-group"],
        "relega-restaurant" => &["relega-restaurant"],
        "relega-store" => &["relega-store"],
        "relega-webhook-example" => &["relega-webhook"],
        "relega-bench" => &["relega-bench"],
        "relega-cli" => &["relega"],
        "relega-observer" => &["relega-observer"],
        _ => &[],
    };
    for target in targets {
        if target.kind.iter().any(|kind| kind == "bin")
            && !allowed_bins.contains(&target.name.as_str())
        {
            errors.push(format!(
                "forbidden binary target: {from} -> bin `{}` (add a rule in xtask/src/graph.rs)",
                target.name
            ));
        }
    }
}

fn is_forbidden_adapter_crate(name: &str) -> bool {
    const FORBIDDEN_PREFIXES: &[&str] = &[
        "actix", "axum", "deadpool", "hyper", "poem", "redis", "reqwest", "rocket", "rusqlite",
        "salvo", "sqlx", "tokio", "topcoat", "ureq", "warp",
    ];
    FORBIDDEN_PREFIXES
        .iter()
        .any(|prefix| name == *prefix || name.starts_with(&format!("{prefix}-")))
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative dependency allowlist covering cluster, webapp, agent, mcp, and otel crates"
)]
fn permitted_addon(from: &str, to: &str, kind: &str, optional: bool) -> Option<bool> {
    if let Some(allowed) = permitted_runtime_addon(from, to, kind, optional)
        .or_else(|| permitted_storage_addon(from, to, kind, optional))
    {
        return Some(allowed);
    }
    match from {
        "relega-cluster-net" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "relega-cluster"
                        | "relega-inspect-wire"
                        | "rustls"
                        | "serde"
                        | "serde_json"
                        | "sha2"
                        | "socket2"
                        | "thiserror"
                        | "tokio"
                        | "tokio-rustls"
                        | "tracing"
                ) | (
                    "dev",
                    "pretty_assertions"
                        | "rcgen"
                        | "relega-core"
                        | "relega-room"
                        | "relega-sqlite"
                        | "relega-storage"
                        | "tempfile"
                        | "turmoil"
                )
            ) || (kind == "normal"
                && optional
                && matches!(to, "metrics" | "rcgen" | "relega-core" | "relega-storage")),
        ),
        "relega-cluster-store" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "redb"
                        | "relega-cluster"
                        | "relega-cluster-net"
                        | "relega-core"
                        | "relega-storage"
                        | "serde"
                        | "serde_json"
                        | "thiserror"
                        | "tokio"
                        | "tracing"
                ) | (
                    "dev",
                    "pretty_assertions"
                        | "rcgen"
                        | "relega-agent"
                        | "relega-omni"
                        | "relega-room"
                        | "relega-sqlite"
                        | "relega-tokio"
                        | "tempfile"
                        | "turmoil"
                )
            ) || (kind == "normal" && optional && to == "metrics"),
        ),
        "relega-cluster-archive-s3" => Some(matches!(
            (kind, to),
            (
                "normal",
                "hmac"
                    | "relega-cluster-store"
                    | "reqwest"
                    | "serde"
                    | "serde_json"
                    | "sha2"
                    | "thiserror"
                    | "tokio"
                    | "tracing"
                    | "url"
            ) | (
                "dev",
                "pretty_assertions"
                    | "relega-cluster-net"
                    | "relega-core"
                    | "relega-storage"
                    | "tempfile"
                    | "tokio"
            )
        )),
        "relega-cluster-telegram" => Some(matches!(
            (kind, to),
            (
                "normal",
                "relega-telegram-client"
                    | "relega-cluster"
                    | "relega-cluster-net"
                    | "relega-core"
                    | "relega-tokio"
                    | "serde"
                    | "serde_json"
                    | "thiserror"
            ) | (
                "dev",
                "axum" | "rcgen" | "relega-axum" | "tempfile" | "tokio"
            )
        )),
        "relega-agent" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "regex"
                        | "relega-core"
                        | "relega-flow"
                        | "relega-macros"
                        | "relega-omni"
                        | "relega-storage"
                        | "schemars"
                        | "serde"
                        | "serde_json"
                        | "thiserror"
                        | "tokio"
                        | "tracing"
                ) | (
                    "dev",
                    "http" | "http-body-util" | "pretty_assertions" | "tokio" | "tower"
                )
            ) || (kind == "normal"
                && optional
                && matches!(
                    to,
                    "axum"
                        | "bytes"
                        | "futures-util"
                        | "relega-inspect"
                        | "reqwest"
                        | "rig-core"
                        | "secrecy"
                        | "subtle"
                )),
        ),
        "relega-slack" => Some(
            matches!(
                (kind, to),
                ("normal", "secrecy" | "serde" | "serde_json" | "thiserror")
                    | (
                        "dev",
                        "http-body-util"
                            | "pretty_assertions"
                            | "relega-sqlite"
                            | "relega-storage"
                            | "tempfile"
                            | "tokio"
                            | "tower"
                    )
            ) || (kind == "normal"
                && optional
                && matches!(
                    to,
                    "axum"
                        | "futures-util"
                        | "hmac"
                        | "relega-omni"
                        | "reqwest"
                        | "sha2"
                        | "subtle"
                        | "tokio"
                        | "tokio-tungstenite"
                        | "tracing"
                )),
        ),
        "relega-sandbox" => Some(
            matches!(
                (kind, to),
                ("normal", "serde" | "serde_json" | "thiserror")
                    | ("dev", "pretty_assertions" | "relega-omni" | "tokio")
            ) || (kind == "normal"
                && optional
                && matches!(
                    to,
                    "relega-agent"
                        | "relega-core"
                        | "schemars"
                        | "tokio"
                        | "wasmtime"
                        | "wasmtime-wasi"
                )),
        ),
        "relega-cli" => Some(matches!(
            (kind, to),
            ("normal", "clap" | "serde" | "serde_json" | "thiserror")
                | ("dev", "pretty_assertions" | "tempfile")
        )),
        "relega-voice" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "relega-agent"
                        | "relega-omni"
                        | "relega-storage"
                        | "secrecy"
                        | "serde"
                        | "serde_json"
                        | "thiserror"
                        | "tokio"
                        | "tracing"
                ) | ("dev", "pretty_assertions" | "tokio")
            ) || (kind == "normal"
                && optional
                && matches!(
                    to,
                    "futures-util"
                        | "opus-pure"
                        | "relega-discord-voice"
                        | "reqwest"
                        | "str0m"
                        | "tokio-tungstenite"
                )),
        ),
        "relega-a2a" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "relega-agent"
                        | "relega-omni"
                        | "relega-storage"
                        | "secrecy"
                        | "serde"
                        | "serde_json"
                        | "subtle"
                        | "thiserror"
                        | "tokio"
                        | "tracing"
                ) | ("dev", "pretty_assertions" | "tokio")
            ) || (kind == "normal"
                && optional
                && matches!(to, "axum" | "bytes" | "futures-util" | "http" | "reqwest")),
        ),
        "relega-mcp" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "ed25519-dalek"
                        | "hmac"
                        | "relega-agent"
                        | "relega-omni"
                        | "relega-storage"
                        | "rmcp"
                        | "secrecy"
                        | "serde"
                        | "serde_json"
                        | "sha2"
                        | "subtle"
                        | "thiserror"
                        | "tokio"
                        | "tracing"
                ) | (
                    "dev",
                    "http-body-util" | "pretty_assertions" | "relega-storage" | "tokio"
                )
            ) || (kind == "normal"
                && optional
                && matches!(to, "axum" | "http" | "reqwest" | "tower")),
        ),
        "relega-otel" => Some(matches!(
            (kind, to),
            (
                "normal",
                "opentelemetry"
                    | "opentelemetry-otlp"
                    | "opentelemetry_sdk"
                    | "relega-core"
                    | "reqwest"
                    | "serde"
                    | "thiserror"
                    | "tracing"
                    | "tracing-opentelemetry"
                    | "tracing-subscriber"
            ) | (
                "dev",
                "opentelemetry_sdk"
                    | "pretty_assertions"
                    | "serde_json"
                    | "tokio"
                    | "tracing-subscriber"
            )
        )),
        "relega-telegram-webapp" => Some(matches!(
            (kind, to),
            (
                "normal",
                "ed25519-dalek"
                    | "hmac"
                    | "relega-telegram-client"
                    | "relega-telegram-types"
                    | "secrecy"
                    | "serde"
                    | "serde_json"
                    | "sha2"
                    | "subtle"
                    | "thiserror"
                    | "tracing"
            ) | ("dev", "pretty_assertions" | "relega-testing" | "tokio")
        )),
        _ => permitted_example(from, to, kind, optional),
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative dependency allowlist covering storage, flow, i18n, and database crates"
)]
fn permitted_storage_addon(from: &str, to: &str, kind: &str, optional: bool) -> Option<bool> {
    match from {
        "relega-storage" => Some(matches!(
            (kind, to),
            (
                "normal",
                "relega-core" | "serde" | "serde_json" | "thiserror"
            ) | ("dev", "pretty_assertions" | "tokio")
        )),
        "relega-flow" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "relega-core"
                        | "relega-macros"
                        | "relega-storage"
                        | "serde"
                        | "serde_json"
                        | "thiserror"
                ) | ("dev", "pretty_assertions" | "tokio")
            ) || (kind == "normal"
                && optional
                && matches!(
                    to,
                    "relega-discord-types" | "relega-telegram-types" | "relega-telegram-client"
                )),
        ),
        "relega-i18n" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "relega-core" | "relega-macros" | "serde_json" | "thiserror" | "toml"
                ) | (
                    "dev",
                    "pretty_assertions"
                        | "relega-telegram-client"
                        | "relega-core"
                        | "relega-testing"
                        | "relega-telegram-types"
                        | "tempfile"
                )
            ) || (kind == "normal"
                && optional
                && matches!(
                    to,
                    "relega-discord-types"
                        | "relega-telegram-client"
                        | "relega-telegram-types"
                        | "fluent-bundle"
                        | "unic-langid"
                )),
        ),
        "relega-postgres" => Some(matches!(
            (kind, to),
            (
                "normal",
                "relega-core" | "relega-storage" | "serde_json" | "tokio" | "tokio-postgres"
            ) | (
                "dev",
                "pretty_assertions"
                    | "relega-flow"
                    | "relega-tokio"
                    | "serde"
                    | "serde_json"
                    | "tokio"
            )
        )),
        "relega-redis" => Some(matches!(
            (kind, to),
            (
                "normal",
                "redis" | "relega-core" | "relega-storage" | "serde" | "serde_json" | "tokio"
            ) | (
                "dev",
                "pretty_assertions"
                    | "relega-core"
                    | "relega-flow"
                    | "relega-tokio"
                    | "serde"
                    | "serde_json"
                    | "tokio"
            )
        )),
        "relega-sqlite" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "relega-core"
                        | "relega-storage"
                        | "rusqlite"
                        | "serde"
                        | "serde_json"
                        | "thiserror"
                ) | (
                    "dev",
                    "pretty_assertions"
                        | "relega-telegram-client"
                        | "relega-core"
                        | "relega-tokio"
                        | "relega-telegram-types"
                        | "serde"
                        | "serde_json"
                        | "tempfile"
                        | "tokio"
                )
            ) || (kind == "normal" && optional && to == "tokio"),
        ),
        _ => None,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative dependency allowlist covering runtime, inspect, observer, and axum crates"
)]
fn permitted_runtime_addon(from: &str, to: &str, kind: &str, optional: bool) -> Option<bool> {
    match from {
        "relega-device" => Some(matches!(
            (kind, to),
            ("normal", "relega-core")
                | (
                    "dev",
                    "pretty_assertions"
                        | "relega-cluster-net"
                        | "relega-core"
                        | "relega-room"
                        | "relega-sqlite"
                        | "relega-storage"
                        | "tokio"
                )
        )),
        "relega-tokio" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "parking_lot"
                        | "relega-core"
                        | "relega-telegram-client"
                        | "rustc-hash"
                        | "tokio"
                        | "thiserror"
                        | "tracing"
                ) | (
                    "dev",
                    "relega-macros"
                        | "relega-storage"
                        | "relega-testing"
                        | "relega-telegram-reqwest"
                        | "serde_json"
                        | "tokio"
                )
            ) || (kind == "normal"
                && optional
                && matches!(
                    to,
                    "cbor4ii" | "serde" | "serde_json" | "getrandom" | "metrics" | "relega-storage"
                )),
        ),
        "relega-inspect-wire" => Some(
            matches!((kind, to), ("normal", "serde"))
                || (kind == "normal" && optional && matches!(to, "relega-storage" | "serde_json")),
        ),
        "relega-inspect" => Some(matches!(
            (kind, to),
            (
                "normal",
                "axum"
                    | "futures-core"
                    | "parking_lot"
                    | "relega-cluster-net"
                    | "relega-core"
                    | "relega-inspect-wire"
                    | "relega-storage"
                    | "relega-tokio"
                    | "serde"
                    | "serde_json"
                    | "subtle"
                    | "tokio"
                    | "tracing"
            ) | (
                "dev",
                "http"
                    | "http-body-util"
                    | "pretty_assertions"
                    | "relega-cluster-net"
                    | "tempfile"
                    | "tokio"
                    | "tower"
            )
        )),
        "relega-observer" => Some(matches!(
            (kind, to),
            (
                "normal",
                "clap"
                    | "http"
                    | "http-body-util"
                    | "hyper"
                    | "hyper-util"
                    | "ratatui"
                    | "tachyonfx"
                    | "relega-cluster-net"
                    | "relega-core"
                    | "relega-inspect"
                    | "relega-inspect-wire"
                    | "relega-storage"
                    | "relega-tokio"
                    | "serde"
                    | "serde_json"
                    | "tempfile"
                    | "thiserror"
                    | "tokio"
            )
        )),
        "relega-observer-wasm" => Some(matches!(
            (kind, to),
            (
                "normal",
                "ratatui"
                    | "ratzilla"
                    | "relega-cluster"
                    | "relega-core"
                    | "relega-inspect-wire"
                    | "relega-observer"
                    | "relega-storage"
                    | "serde"
                    | "serde_json"
                    | "wasm-bindgen"
                    | "web-sys"
            )
        )),
        "relega-axum" => Some(
            matches!(
                (kind, to),
                ("normal", "axum" | "http" | "tokio")
                    | (
                        "dev",
                        "bytes"
                            | "http-body"
                            | "pretty_assertions"
                            | "relega-storage"
                            | "relega-testing"
                            | "serde_json"
                            | "tokio"
                            | "tower"
                    )
            ) || (kind == "normal"
                && optional
                && matches!(
                    to,
                    "ed25519-dalek"
                        | "futures-util"
                        | "http-body-util"
                        | "relega-core"
                        | "relega-discord-types"
                        | "relega-telegram-client"
                        | "relega-tokio"
                        | "serde"
                        | "serde_json"
                )),
        ),
        _ => None,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative dependency allowlist covering every example crate in the workspace"
)]
fn permitted_example(from: &str, to: &str, kind: &str, optional: bool) -> Option<bool> {
    match from {
        "relega-room" => Some(
            matches!(
                (kind, to),
                ("normal", "relega-core" | "relega-macros")
                    | (
                        "dev",
                        "relega-cluster"
                            | "relega-sqlite"
                            | "relega-storage"
                            | "relega-tokio"
                            | "serde_json"
                            | "tempfile"
                            | "tokio"
                    )
            ) || (kind == "normal" && optional && to == "serde"),
        ),
        "relega-webchat" => Some(matches!(
            (kind, to),
            (
                "normal",
                "relega-core" | "relega-tokio" | "relega-room" | "tokio" | "axum"
            ) | ("dev", "futures-util" | "tokio-tungstenite")
        )),
        "relega-webrooms" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "relega-axum"
                        | "relega-cluster"
                        | "relega-cluster-net"
                        | "relega-core"
                        | "relega-macros"
                        | "relega-room"
                        | "relega-storage"
                        | "relega-tokio"
                        | "tokio"
                        | "axum"
                        | "futures-util"
                        | "serde"
                        | "serde_json"
                        | "tracing"
                ) | (
                    "dev",
                    "futures-util" | "relega-cluster-net" | "tempfile" | "tokio-tungstenite"
                )
            ) || (kind == "normal" && optional && to == "relega-sqlite"),
        ),
        "relega-agent-example" => Some(matches!(
            (kind, to),
            (
                "normal",
                "axum"
                    | "relega-agent"
                    | "relega-core"
                    | "relega-flow"
                    | "relega-inspect"
                    | "relega-mcp"
                    | "relega-omni"
                    | "relega-otel"
                    | "relega-sqlite"
                    | "relega-storage"
                    | "relega-tokio"
                    | "serde"
                    | "serde_json"
                    | "tokio"
                    | "tracing"
                    | "tracing-subscriber"
            ) | (
                "dev",
                "http" | "http-body-util" | "pretty_assertions" | "tempfile" | "tower"
            )
        )),
        "relega-discord-example" => Some(
            matches!(
                (kind, to),
                (
                    "normal",
                    "relega-core"
                        | "relega-discord"
                        | "relega-discord-client"
                        | "relega-discord-gateway"
                        | "relega-discord-reqwest"
                        | "relega-discord-types"
                        | "relega-tokio"
                        | "serde"
                        | "serde_json"
                        | "thiserror"
                        | "tokio"
                        | "tracing"
                ) | ("dev", "pretty_assertions" | "tempfile")
            ) || (kind == "normal" && optional && matches!(to, "relega-sqlite" | "relega-storage")),
        ),
        "relega-omnichannel-example" => Some(matches!(
            (kind, to),
            (
                "normal",
                "axum"
                    | "relega-discord"
                    | "relega-discord-client"
                    | "relega-i18n"
                    | "relega-omni"
                    | "relega-sqlite"
                    | "relega-storage"
                    | "relega-telegram-client"
                    | "relega-telegram-types"
                    | "serde"
                    | "serde_json"
                    | "tokio"
                    | "tracing"
            ) | (
                "dev",
                "pretty_assertions"
                    | "rcgen"
                    | "relega-cluster"
                    | "relega-cluster-net"
                    | "relega-cluster-store"
                    | "relega-inspect"
                    | "relega-slack"
                    | "tempfile"
                    | "tower"
            )
        )),
        "relega-webhook-example" => Some(matches!(
            (kind, to),
            (
                "normal",
                "axum" | "relega" | "relega-telegram-client" | "tokio"
            ) | (
                "dev",
                "http" | "http-body-util" | "relega-testing" | "serde_json" | "tower"
            )
        )),
        "relega-group" => Some(matches!(
            (kind, to),
            (
                "normal",
                "relega-telegram-client"
                    | "relega-core"
                    | "relega-macros"
                    | "relega-sqlite"
                    | "relega-storage"
                    | "relega-tokio"
                    | "serde"
                    | "serde_json"
                    | "thiserror"
                    | "tokio"
            ) | (
                "dev",
                "pretty_assertions" | "relega-testing" | "tempfile" | "tokio"
            )
        )),
        "relega-restaurant" => Some(matches!(
            (kind, to),
            (
                "normal",
                "relega-telegram-client"
                    | "relega-core"
                    | "relega-flow"
                    | "relega-i18n"
                    | "relega-inspect"
                    | "relega-telegram-reqwest"
                    | "relega-sqlite"
                    | "relega-storage"
                    | "relega-tokio"
                    | "relega-telegram-types"
                    | "serde"
                    | "serde_json"
                    | "thiserror"
                    | "tokio"
            ) | (
                "dev",
                "insta" | "pretty_assertions" | "relega-testing" | "tempfile" | "tokio"
            )
        )),
        "relega-store" => Some(matches!(
            (kind, to),
            (
                "normal",
                "relega-telegram-client"
                    | "relega-core"
                    | "relega-macros"
                    | "relega-sqlite"
                    | "relega-storage"
                    | "serde"
                    | "serde_json"
                    | "thiserror"
            ) | (
                "dev",
                "pretty_assertions" | "relega-testing" | "relega-tokio" | "tempfile" | "tokio"
            )
        )),
        "relega-bench" => Some(matches!(
            (kind, to),
            (
                "normal",
                "axum"
                    | "clap"
                    | "ed25519-dalek"
                    | "futures-util"
                    | "hmac"
                    | "http"
                    | "http-body-util"
                    | "hyper"
                    | "hyper-util"
                    | "relega-axum"
                    | "relega-discord"
                    | "relega-discord-cache"
                    | "relega-discord-client"
                    | "relega-discord-gateway"
                    | "relega-discord-reqwest"
                    | "relega-discord-types"
                    | "relega-telegram-client"
                    | "relega-cluster"
                    | "relega-core"
                    | "relega-flow"
                    | "relega-i18n"
                    | "relega-macros"
                    | "relega-telegram-reqwest"
                    | "relega-sqlite"
                    | "relega-storage"
                    | "relega-testing"
                    | "relega-tokio"
                    | "relega-telegram-types"
                    | "relega-telegram-webapp"
                    | "reqwest"
                    | "serde"
                    | "serde_json"
                    | "sha2"
                    | "tempfile"
                    | "thiserror"
                    | "tokio"
                    | "tokio-tungstenite"
            ) | ("dev", "pretty_assertions")
        )),
        _ => None,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative dependency policy table for internal and external crate edges"
)]
fn permitted(
    from: &str,
    to: &str,
    kind: &str,
    optional: bool,
    internal: bool,
    allowed_internal: &[&str],
) -> bool {
    if let Some(allowed) = permitted_addon(from, to, kind, optional) {
        return allowed;
    }
    if internal {
        allowed_internal.contains(&to)
            || (from == "relega-testing"
                && matches!(
                    to,
                    "relega-agent"
                        | "relega-discord"
                        | "relega-discord-cache"
                        | "relega-discord-client"
                        | "relega-discord-types"
                        | "relega-omni"
                        | "relega-tokio"
                        | "relega-flow"
                        | "relega-storage"
                )
                && kind == "normal"
                && optional)
            || (from == "relega"
                && matches!(to, "relega-testing" | "relega-cluster")
                && kind == "dev")
            || (from == "relega"
                && matches!(
                    to,
                    "relega-a2a"
                        | "relega-agent"
                        | "relega-axum"
                        | "relega-discord"
                        | "relega-discord-client"
                        | "relega-discord-types"
                        | "relega-flow"
                        | "relega-i18n"
                        | "relega-mcp"
                        | "relega-omni"
                        | "relega-otel"
                        | "relega-sandbox"
                        | "relega-slack"
                        | "relega-voice"
                        | "relega-telegram-client"
                        | "relega-telegram-reqwest"
                        | "relega-telegram-types"
                        | "relega-telegram-ureq"
                        | "relega-tokio"
                        | "relega-telegram-webapp"
                )
                && kind == "normal"
                && optional)
    } else {
        match from {
            "relega-telegram-types" | "relega-discord-types" => {
                kind == "dev" || ALLOWED_TYPES_RUNTIME_DEPS.contains(&to)
            }
            "relega-core" | "relega-telegram-client" | "relega-discord-client" => {
                let allowed = if from == "relega-core" {
                    ALLOWED_CORE_RUNTIME_DEPS
                } else {
                    ALLOWED_CLIENT_RUNTIME_DEPS
                };
                !is_forbidden_adapter_crate(to)
                    && (kind == "dev"
                        || allowed.contains(&to)
                        || (from == "relega-telegram-client" && optional && to == "metrics"))
            }
            "relega-testing" => {
                matches!(to, "serde" | "serde_json")
                    || (to == "tokio" && (optional || kind == "dev"))
                    || (kind == "dev" && matches!(to, "insta" | "pretty_assertions"))
            }
            "relega-telegram-http" => matches!(to, "url" | "serde_json" | "thiserror"),
            "relega-discord-ratelimit" => kind == "dev",
            "relega-discord-http" => {
                kind == "dev" || matches!(to, "url" | "serde_json" | "thiserror")
            }
            "relega-discord-ureq" => {
                matches!((kind, to), ("normal", "ureq" | "parking_lot"))
                    || (kind == "dev" && matches!(to, "pretty_assertions" | "serde_json"))
            }
            "relega-discord-reqwest" => {
                matches!(to, "parking_lot" | "reqwest" | "tokio")
                    || (kind == "dev" && matches!(to, "pretty_assertions" | "serde_json"))
            }
            "relega-discord-gateway" => {
                matches!(
                    to,
                    "flate2"
                        | "futures-util"
                        | "ruzstd"
                        | "serde"
                        | "serde_json"
                        | "thiserror"
                        | "tokio"
                        | "tokio-tungstenite"
                        | "tracing"
                ) || (kind == "dev" && to == "pretty_assertions")
            }
            "relega-discord-cache" => {
                matches!(
                    to,
                    "parking_lot" | "rustc-hash" | "serde" | "serde_json" | "thiserror"
                ) || (kind == "dev" && matches!(to, "pretty_assertions" | "tokio"))
            }
            "relega-discord-voice" => {
                matches!(
                    to,
                    "aes-gcm"
                        | "chacha20poly1305"
                        | "futures-util"
                        | "reqwest"
                        | "serde"
                        | "serde_json"
                        | "subtle"
                        | "thiserror"
                        | "tokio"
                        | "tokio-tungstenite"
                        | "url"
                ) || (kind == "normal"
                    && optional
                    && matches!(
                        to,
                        "getrandom"
                            | "hkdf"
                            | "hmac"
                            | "hpke"
                            | "openmls"
                            | "openmls_basic_credential"
                            | "openmls_memory_storage"
                            | "openmls_traits"
                            | "p256"
                            | "sha2"
                            | "tls_codec"
                    ))
                    || (kind == "dev" && matches!(to, "pretty_assertions" | "tokio"))
            }
            "relega-discord-activities" => {
                matches!(to, "serde" | "serde_json" | "sha2" | "thiserror")
                    || (kind == "dev" && to == "pretty_assertions")
            }
            "relega-cluster-discord" => {
                matches!(to, "serde" | "serde_json" | "thiserror")
                    || (kind == "dev"
                        && matches!(to, "pretty_assertions" | "rcgen" | "tempfile" | "tokio"))
            }
            "relega-discord" => {
                matches!(to, "parking_lot" | "serde_json" | "thiserror" | "tokio")
                    || (kind == "dev" && matches!(to, "pretty_assertions" | "serde"))
            }
            "relega-omni" => {
                matches!(to, "serde" | "serde_json" | "sha2" | "thiserror")
                    || (kind == "normal"
                        && optional
                        && matches!(
                            to,
                            "axum" | "http" | "http-body-util" | "subtle" | "tokio" | "tracing"
                        ))
                    || (kind == "dev" && matches!(to, "pretty_assertions" | "tokio"))
            }
            "relega-telegram-ureq" => {
                matches!((kind, to), ("normal", "ureq") | ("dev", "serde_json"))
            }
            "relega-telegram-reqwest" => {
                matches!(
                    to,
                    "bytes" | "http-body" | "reqwest" | "serde_json" | "thiserror" | "tokio"
                )
            }
            "relega" => kind == "dev" || !is_forbidden_adapter_crate(to),
            "xtask" => true,
            _ => false,
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative workspace package dependency layer matrix"
)]
fn inspect(metadata: &Metadata) -> Result<BTreeSet<String>> {
    let packages: BTreeSet<_> = metadata.packages.iter().map(|p| p.name.as_str()).collect();
    let mut graph = BTreeSet::new();
    let mut errors = Vec::new();
    for package in &metadata.packages {
        let from = package.name.as_str();
        // Allowed internal edges always point downwards, ruling out cycles by construction.
        let allowed_internal: &[&str] = match from {
            "relega-telegram-types"
            | "relega-discord-types"
            | "relega-macros"
            | "relega-tokio"
            | "relega-inspect-wire"
            | "relega-inspect"
            | "relega-observer"
            | "relega-observer-wasm"
            | "relega-axum"
            | "relega-cluster"
            | "relega-cluster-net"
            | "relega-cluster-store"
            | "relega-cluster-archive-s3"
            | "relega-cluster-telegram"
            | "relega-device"
            | "relega-storage"
            | "relega-flow"
            | "relega-i18n"
            | "relega-telegram-webapp"
            | "relega-a2a"
            | "relega-agent"
            | "relega-mcp"
            | "relega-otel"
            | "relega-sandbox"
            | "relega-slack"
            | "relega-voice"
            | "relega-sqlite"
            | "relega-postgres"
            | "relega-redis"
            | "xtask"
            | "relega-room"
            | "relega-webchat"
            | "relega-webrooms"
            | "relega-agent-example"
            | "relega-discord-example"
            | "relega-omnichannel-example"
            | "relega-group"
            | "relega-restaurant"
            | "relega-store"
            | "relega-webhook-example"
            | "relega-bench"
            | "relega-cli" => &[],
            "relega-core" | "relega-telegram-client" => &["relega-telegram-types"],
            "relega-discord-client"
            | "relega-discord-gateway"
            | "relega-discord-voice"
            | "relega-discord-activities" => &["relega-discord-types"],
            "relega-cluster-discord" => &[
                "relega-cluster",
                "relega-cluster-net",
                "relega-discord-client",
                "relega-discord-types",
            ],
            "relega-discord-ratelimit" => &["relega-discord-client", "relega-discord-types"],
            "relega-discord-http" => &[
                "relega-discord-client",
                "relega-discord-ratelimit",
                "relega-discord-types",
            ],
            "relega-discord-reqwest" | "relega-discord-ureq" => &[
                "relega-discord-client",
                "relega-discord-http",
                "relega-discord-ratelimit",
                "relega-discord-types",
            ],
            "relega-discord-cache" => &["relega-discord-types", "relega-storage"],
            "relega-discord" => &[
                "relega-axum",
                "relega-discord-activities",
                "relega-discord-cache",
                "relega-discord-client",
                "relega-discord-gateway",
                "relega-discord-reqwest",
                "relega-discord-types",
                "relega-discord-ureq",
                "relega-discord-voice",
                "relega-flow",
                "relega-i18n",
                "relega-macros",
            ],
            "relega-omni" => &[
                "relega-axum",
                "relega-cluster-net",
                "relega-cluster-store",
                "relega-core",
                "relega-discord",
                "relega-discord-client",
                "relega-discord-gateway",
                "relega-discord-reqwest",
                "relega-discord-types",
                "relega-flow",
                "relega-i18n",
                "relega-inspect",
                "relega-macros",
                "relega-storage",
                "relega-telegram-client",
                "relega-telegram-reqwest",
                "relega-telegram-types",
                "relega-tokio",
            ],
            "relega-telegram-http" => &["relega-telegram-client"],
            "relega-telegram-reqwest" | "relega-telegram-ureq" => {
                &["relega-telegram-client", "relega-telegram-http"]
            }
            "relega-testing" => &[
                "relega-core",
                "relega-telegram-client",
                "relega-telegram-types",
            ],
            "relega" => &[
                "relega-telegram-types",
                "relega-core",
                "relega-telegram-client",
                "relega-macros",
            ],
            _ => {
                bail!("add a layer rule for {from} in xtask/src/graph.rs");
            }
        };
        check_binary_targets(from, &package.targets, &mut errors);
        let mut edges = BTreeSet::new();
        for dependency in &package.dependencies {
            let to = dependency.name.as_str();
            let kind = dependency.kind.as_deref().unwrap_or("normal");
            let internal = packages.contains(to);
            if !permitted(
                from,
                to,
                kind,
                dependency.optional,
                internal,
                allowed_internal,
            ) {
                errors.push(format!("forbidden dependency: {from} -> {to} ({kind})"));
            }
            if internal {
                edges.insert(match kind {
                    "normal" if dependency.optional => format!("{to} [optional]"),
                    "normal" => to.to_owned(),
                    _ => format!("{to} [{kind}]"),
                });
            }
        }
        let targets = if edges.is_empty() {
            "∅".to_owned()
        } else {
            edges.into_iter().collect::<Vec<_>>().join(", ")
        };
        graph.insert(format!("{from} -> {targets}"));
    }
    if errors.is_empty() {
        Ok(graph)
    } else {
        bail!("{}", errors.join("\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use pretty_assertions::assert_eq;

    #[test]
    fn accepts_clean_layered_workspace() {
        let data: Metadata = serde_json::from_str(
            r#"{"packages":[
                {"name":"relega-telegram-types","dependencies":[{"name":"serde"},{"name":"serde_json"},{"name":"pretty_assertions","kind":"dev"}],"targets":[{"name":"relega_telegram_types","kind":["lib"]}]},
                {"name":"relega-core","dependencies":[{"name":"relega-telegram-types"},{"name":"thiserror"},{"name":"tracing"}],"targets":[{"name":"relega_core","kind":["lib"]}]},
                {"name":"relega-telegram-client","dependencies":[{"name":"relega-telegram-types"},{"name":"serde_json"},{"name":"thiserror"}]},
                {"name":"relega-macros","dependencies":[]},
                {"name":"relega","dependencies":[{"name":"relega-telegram-types"},{"name":"relega-core"},{"name":"relega-telegram-client"},{"name":"relega-macros"}],"targets":[{"name":"relega","kind":["lib"]}]},
                {"name":"xtask","dependencies":[{"name":"clap"},{"name":"serde"}],"targets":[{"name":"xtask","kind":["bin"]}]}
            ]}"#,
        )
        .expect("valid metadata fixture");
        let graph = inspect(&data).expect("clean graph must pass");
        assert!(graph.contains("relega-telegram-types -> ∅"));
        assert!(graph.contains("relega-core -> relega-telegram-types"));
        assert!(graph.contains("relega-telegram-client -> relega-telegram-types"));
        assert!(graph.contains("relega-macros -> ∅"));
        assert!(graph.contains(
            "relega -> relega-core, relega-macros, relega-telegram-client, relega-telegram-types"
        ));
        assert!(graph.contains("xtask -> ∅"));
    }

    #[test]
    fn only_an_optional_normal_edge_exposes_the_http_adapter() {
        let mut data: Metadata = serde_json::from_str(r#"{"packages":[
            {"name":"relega-telegram-client","dependencies":[]},
            {"name":"relega-telegram-reqwest","dependencies":[{"name":"relega-telegram-client"},{"name":"reqwest"},{"name":"serde_json"},{"name":"thiserror"},{"name":"tokio"},{"name":"tokio","kind":"dev"}]},
            {"name":"relega","dependencies":[{"name":"relega-telegram-reqwest","optional":true,"rename":"transport"}]}
        ]}"#).expect("HTTP adapter fixture");
        let graph = inspect(&data).expect("adapter may depend on HTTP and Tokio");
        assert!(graph.contains("relega -> relega-telegram-reqwest [optional]"));
        assert!(graph.contains("relega-telegram-reqwest -> relega-telegram-client"));
        for (optional, kind) in [(false, None), (true, Some("build")), (false, Some("dev"))] {
            let edge = &mut data.packages[2].dependencies[0];
            edge.optional = optional;
            edge.kind = kind.map(str::to_owned);
            assert!(
                inspect(&data)
                    .expect_err("forbidden edge")
                    .to_string()
                    .contains("relega -> relega-telegram-reqwest")
            );
        }
    }

    #[test]
    fn cluster_has_no_dependencies_even_in_simulations() {
        let data: Metadata = serde_json::from_str(
            r#"{"packages":[
                {"name":"relega-core","dependencies":[]},
                {"name":"relega-cluster","dependencies":[
                    {"name":"tokio","kind":"dev","rename":"runtime"},
                    {"name":"relega-core","optional":true},
                    {"name":"serde","kind":"build"},
                    {"name":"tracing"}
                ]}
            ]}"#,
        )
        .expect("cluster dependencies");
        let err = inspect(&data).expect_err("dependency leaks").to_string();
        for edge in [
            "tokio (dev)",
            "relega-core (normal)",
            "serde (build)",
            "tracing (normal)",
        ] {
            assert!(err.contains(&format!("relega-cluster -> {edge}")), "{err}");
        }
    }

    #[test]
    fn facade_uses_cluster_only_for_tests() {
        let mut data: Metadata = serde_json::from_str(
            r#"{"packages":[
                {"name":"relega-cluster","dependencies":[]},
                {"name":"relega","dependencies":[{"name":"relega-cluster","kind":"dev"}]}
            ]}"#,
        )
        .expect("cluster fixture");
        let graph = inspect(&data).expect("cluster test dependency");
        assert!(graph.contains("relega-cluster -> ∅"));
        assert!(graph.contains("relega -> relega-cluster [dev]"));
        for (optional, kind) in [(false, None), (true, None), (false, Some("build"))] {
            let edge = &mut data.packages[1].dependencies[0];
            edge.optional = optional;
            edge.kind = kind.map(str::to_owned);
            let err = inspect(&data).expect_err("forbidden edge").to_string();
            assert!(err.contains("relega -> relega-cluster"), "{err}");
        }
    }

    #[test]
    fn tokio_driver_keeps_http_and_test_helpers_in_dev_only() {
        let mut data: Metadata = serde_json::from_str(r#"{"packages":[
            {"name":"relega-core","dependencies":[]},
            {"name":"relega-telegram-client","dependencies":[]},
            {"name":"relega-testing","dependencies":[]},
            {"name":"relega-telegram-reqwest","dependencies":[]},
            {"name":"relega-tokio","dependencies":[
                {"name":"relega-core"},{"name":"relega-telegram-client"},{"name":"tokio"},
                {"name":"thiserror"},{"name":"tracing"},{"name":"tokio","kind":"dev"},
                {"name":"relega-testing","kind":"dev"},{"name":"relega-telegram-reqwest","kind":"dev"},
                {"name":"serde_json","kind":"dev"}
            ]},
            {"name":"relega","dependencies":[{"name":"relega-tokio","optional":true,"rename":"runtime"}]}
        ]}"#).expect("Tokio driver fixture");
        let graph = inspect(&data).expect("isolated Tokio driver");
        assert!(graph.contains("relega -> relega-tokio [optional]"));
        data.packages[5].dependencies[0].optional = false;
        for dependency in &mut data.packages[4].dependencies[6..] {
            dependency.kind = None;
        }
        let error = inspect(&data).expect_err("forbidden edges").to_string();
        for edge in [
            "relega -> relega-tokio (normal)",
            "relega-tokio -> relega-testing (normal)",
            "relega-tokio -> relega-telegram-reqwest (normal)",
            "relega-tokio -> serde_json (normal)",
        ] {
            assert!(error.contains(edge), "missing {edge} in {error}");
        }
    }

    #[test]
    fn runtime_dependencies_stay_in_the_adapter() {
        let data: Metadata = serde_json::from_str(
            r#"{"packages":[
            {"name":"relega-core","dependencies":[{"name":"tokio","kind":"dev"}]},
            {"name":"relega-telegram-client","dependencies":[{"name":"tokio","rename":"runtime"}]},
            {"name":"relega","dependencies":[{"name":"tokio","optional":true}]},
            {"name":"relega-telegram-reqwest","dependencies":[{"name":"relega-core"},{"name":"sqlx"}]},
            {"name":"relega-tokio","dependencies":[{"name":"reqwest","rename":"web"},{"name":"tokio","kind":"build"}]}
        ]}"#,
        )
        .expect("runtime fixture");
        let err = inspect(&data).expect_err("runtime leaks").to_string();
        for edge in [
            "relega-core -> tokio (dev)",
            "relega-telegram-client -> tokio (normal)",
            "relega -> tokio (normal)",
            "relega-telegram-reqwest -> relega-core (normal)",
            "relega-telegram-reqwest -> sqlx (normal)",
            "relega-tokio -> reqwest (normal)",
            "relega-tokio -> tokio (build)",
        ] {
            assert!(err.contains(edge), "missing {edge} in {err}");
        }
    }

    #[test]
    fn neutral_builds_reject_transitive_telegram_dependencies() {
        let core = "relega-core v0.1.0\n";
        let runtime = format!("{core}relega-tokio v0.1.0\ntokio v1.0\n");
        let web = format!("{runtime}axum v0.8.9\nhyper v1.0\n");
        for (build, tree) in [
            (Build::Actors, core),
            (Build::ActorRuntime, runtime.as_str()),
            (Build::WebChat, web.as_str()),
        ] {
            check_tree("test", build, tree).expect("independent build");
            for forbidden in [
                "relega",
                "relega-telegram-client",
                "relega-telegram-types",
                "relega-testing",
            ] {
                let leak = format!("{tree}{forbidden} v0.1.0");
                let err = check_tree("test", build, &leak).expect_err("Telegram dependency");
                assert!(err.to_string().contains(forbidden));
            }
        }
        assert!(check_tree("test", Build::Actors, &runtime).is_err());
        assert!(check_tree("test", Build::ActorRuntime, &web).is_err());
        assert!(check_tree("test", Build::WebChat, core).is_err());
    }

    #[test]
    fn resolved_tree_checks_package_names_and_ignores_paths() {
        let clean = "relega v0.1.0 (/tmp/tokio/relega)\nserde v1.0.0 (*)\n";
        check_tree("relega", Build::Portable, clean).expect("no HTTP stack");
        for name in [
            "relega-telegram-http",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-reqwest",
            "reqwest",
            "hyper",
            "tokio",
            "relega-tokio",
        ] {
            let tree = format!("{clean}{name} v1.0.0 (*)");
            let error = check_tree("relega", Build::Portable, &tree).expect_err("transitive leak");
            assert!(error.to_string().contains(&format!("relega -> {name}")));
        }
    }

    #[test]
    fn blocking_adapter_works_without_async_http_or_tokio() {
        let tree = "relega v0.1.0\nrelega-telegram-ureq v0.1.0\nureq v3.6.0\nrelega-telegram-http v0.1.0\n";
        check_tree("relega", Build::Blocking, tree).expect("sync feature");
        assert!(check_tree("relega", Build::Blocking, "relega v0.1.0").is_err());
        assert!(check_tree("relega", Build::DefaultFacade, tree).is_err());
        for name in [
            "reqwest",
            "hyper",
            "relega-telegram-reqwest",
            "tokio",
            "relega-tokio",
        ] {
            let leak = format!("{tree}{name} v1.0.0");
            assert!(check_tree("relega-telegram-ureq", Build::Blocking, &leak).is_err());
        }
    }

    #[test]
    fn runtime_feature_enables_only_the_driver() {
        let tree = "relega v0.1.0\nrelega-tokio v0.1.0\ntokio v1.0.0\n";
        check_tree("relega", Build::Runtime, tree).expect("Tokio without HTTP");
        assert!(check_tree("relega", Build::DefaultFacade, tree).is_err());
        let default = "relega v0.1.0\nrelega-telegram-reqwest v0.1.0\ntokio v1.0.0\n";
        check_tree("relega", Build::DefaultFacade, default).expect("Tokio via reqwest");
        assert!(check_tree("relega", Build::Runtime, "relega v0.1.0").is_err());
        for name in [
            "reqwest",
            "hyper",
            "relega-telegram-reqwest",
            "relega-telegram-ureq",
            "ureq",
            "relega-telegram-http",
        ] {
            let leak = format!("{tree}{name} v1.0.0");
            assert!(check_tree("relega-tokio", Build::Runtime, &leak).is_err());
        }
    }

    #[test]
    fn testing_is_a_dev_dependency_of_the_facade_only() {
        let mut data: Metadata = serde_json::from_str(
            r#"{"packages":[
            {"name":"relega-testing","dependencies":[{"name":"relega-core"},{"name":"serde_json"},{"name":"relega-tokio","optional":true},{"name":"tokio","optional":true}]},
            {"name":"relega-core","dependencies":[]},
            {"name":"relega-tokio","dependencies":[]},
            {"name":"relega","dependencies":[{"name":"relega-testing","kind":"dev"}]}
        ]}"#,
        )
        .expect("testing graph");
        let graph = inspect(&data).expect("testing dependencies");
        assert!(graph.contains("relega -> relega-testing [dev]"));
        assert!(graph.contains("relega-testing -> relega-core, relega-tokio [optional]"));
        data.packages[3].dependencies[0].kind = None;
        data.packages[0].dependencies[2].optional = false;
        let error = inspect(&data).expect_err("no runtime edge").to_string();
        assert!(error.contains("relega -> relega-testing (normal)"));
        assert!(error.contains("relega-testing -> relega-tokio (normal)"));
    }

    #[test]
    fn rejects_back_edges_aliases_and_unapproved_runtime_dependencies() {
        let data: Metadata = serde_json::from_str(
            r#"{"packages":[
                {"name":"relega-telegram-types","dependencies":[{"name":"tokio","kind":null},{"name":"relega-core","rename":"core"}]},
                {"name":"relega-core","dependencies":[{"name":"reqwest","rename":"http"},{"name":"sqlx-postgres","kind":"dev"},{"name":"axum","kind":"build"}]},
                {"name":"xtask","dependencies":[{"name":"relega-telegram-types"}]}
            ]}"#,
        )
        .expect("valid metadata fixture");
        let err = inspect(&data)
            .expect_err("forbidden edges must fail")
            .to_string();
        assert_eq!(err.lines().count(), 6, "{err}");
        for edge in [
            "relega-telegram-types -> tokio (normal)",
            "relega-telegram-types -> relega-core (normal)",
            "relega-core -> reqwest (normal)",
            "relega-core -> sqlx-postgres (dev)",
            "relega-core -> axum (build)",
            "xtask -> relega-telegram-types (normal)",
        ] {
            assert!(err.contains(edge), "missing `{edge}` in:\n{err}");
        }
    }

    #[test]
    fn standalone_client_and_bot_core_are_siblings() {
        let data: Metadata = serde_json::from_str(r#"{"packages":[
            {"name":"relega-telegram-client","dependencies":[{"name":"relega-core"},{"name":"reqwest","kind":"dev"}]},
            {"name":"relega-core","dependencies":[{"name":"relega-telegram-client"}]}
        ]}"#).expect("client boundary fixture");
        let err = inspect(&data)
            .expect_err("forbidden client edges")
            .to_string();
        assert!(err.contains("relega-telegram-client -> relega-core (normal)"));
        assert!(err.contains("relega-core -> relega-telegram-client (normal)"));
        assert!(err.contains("relega-telegram-client -> reqwest (dev)"));
    }

    #[test]
    fn rejects_unknown_workspace_packages() {
        let data: Metadata = serde_json::from_str(
            r#"{"packages":[
                {"name":"relega-rogue","dependencies":[]}
            ]}"#,
        )
        .expect("valid metadata fixture");
        let err = inspect(&data)
            .expect_err("unknown package must fail")
            .to_string();
        assert!(err.contains("add a layer rule for relega-rogue"), "{err}");
    }

    #[test]
    fn postgres_and_redis_backends_are_mutually_exclusive() {
        let pg_tree = "relega-postgres v0.1.0\ntokio-postgres v0.7.0\nrelega-storage v0.1.0\n";
        let redis_tree = "relega-redis v0.1.0\nredis v1.8.0\nrelega-storage v0.1.0\n";
        check_tree("relega-postgres", Build::PostgresBackend, pg_tree).expect("clean pg tree");
        check_tree("relega-redis", Build::RedisBackend, redis_tree).expect("clean redis tree");

        for leak in ["redis", "relega-redis"] {
            let bad = format!("{pg_tree}{leak} v0.1.0\n");
            assert!(
                check_tree("relega-postgres", Build::PostgresBackend, &bad)
                    .expect_err("pg must not pull redis")
                    .to_string()
                    .contains(leak)
            );
        }
        for leak in ["tokio-postgres", "relega-postgres"] {
            let bad = format!("{redis_tree}{leak} v0.1.0\n");
            assert!(
                check_tree("relega-redis", Build::RedisBackend, &bad)
                    .expect_err("redis must not pull postgres")
                    .to_string()
                    .contains(leak)
            );
        }
    }

    #[test]
    fn governs_binary_targets_per_package() {
        let invalid: Metadata = serde_json::from_str(
            r#"{"packages":[
                {"name":"relega","dependencies":[],"targets":[{"name":"relega-cli","kind":["bin"]}]},
                {"name":"relega-telegram-types","dependencies":[],"targets":[{"name":"dump","kind":["bin"]}]},
                {"name":"xtask","dependencies":[],"targets":[{"name":"extra","kind":["bin"]}]}
            ]}"#,
        )
        .expect("invalid binary fixture");
        let err = inspect(&invalid)
            .expect_err("unlisted binaries must fail")
            .to_string();
        assert!(err.contains("relega -> bin `relega-cli`"), "{err}");
        assert!(err.contains("relega-telegram-types -> bin `dump`"), "{err}");
        assert!(err.contains("xtask -> bin `extra`"), "{err}");
    }
}
