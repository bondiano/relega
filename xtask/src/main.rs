//! Developer and CI entry point for Relega. All paths are relative to the workspace root.
mod api_check;
mod api_diff;
mod api_watch;
mod backends;
mod bench;
mod book;
mod codegen;
mod consumer;
mod discord_api_check;
mod discord_api_diff;
mod discord_codegen;
mod graph;
mod style;
mod tla;

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use clap::{CommandFactory, Parser, Subcommand, ValueEnum};
use miette::{IntoDiagnostic, Result, WrapErr, bail};

use codegen::Mode as CodegenMode;

#[derive(Debug, Parser)]
#[command(
    name = "cargo relega",
    bin_name = "cargo relega",
    about = "Developer and CI automation harness for Relega"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<CliCommand>,
}

#[derive(Debug, Subcommand, PartialEq, Eq)]
enum CliCommand {
    /// Check and print workspace dependency and binary boundaries
    Graph,
    /// Regenerate Bot API models, typed requests, update dispatch and metadata from `codegen/telegram/api.json`
    Codegen {
        /// Fail if checked-in generated files differ from `codegen/telegram/api.json` without writing
        #[arg(long)]
        check: bool,
    },
    /// Regenerate Discord API v10 models, typed requests, and Gateway/Voice/Webhook metadata
    DiscordCodegen {
        /// Fail if checked-in generated Discord files differ from `codegen/discord/` without writing
        #[arg(long)]
        check: bool,
    },
    /// Verify Bot API version agrees across spec, generated tables, and README
    ApiCheck,
    /// Verify Discord `OpenAPI` 3.1 spec SHA-256 and version agree across source metadata and generated tables
    DiscordApiCheck,
    /// Diff two local Bot API schema snapshots (defaults to 10.4 vs current api.json)
    ApiDiff {
        /// Path to the older Bot API JSON snapshot
        old: Option<PathBuf>,
        /// Path to the newer Bot API JSON snapshot
        new: Option<PathBuf>,
    },
    /// Diff two local Discord `OpenAPI` 3.1 snapshots
    DiscordApiDiff {
        /// Path to the older Discord `OpenAPI` JSON snapshot
        old: PathBuf,
        /// Path to the newer Discord `OpenAPI` JSON snapshot
        new: PathBuf,
    },
    /// Compare pinned Discord `OpenAPI` 3.1 spec against upstream `discord/discord-api-spec` (read-only)
    DiscordApiWatch,
    /// Compare the pinned local snapshot against Telegram changelog and upstream spec
    ApiWatch,
    /// Run pure-Rust style, totality, and CI workflow invariant checks
    Style {
        /// Automatically rewrite eligible two-arm wildcard `match` expressions into `if let`
        #[arg(long)]
        fix: bool,
    },
    /// Run all static checks: graph, api-check, codegen, style, fmt, clippy, machete, cargo-deny
    Lint,
    /// Run workspace or per-layer tests
    Test {
        #[command(subcommand)]
        suite: Option<TestSuite>,
    },
    /// Build workspace documentation with `-D warnings`
    Doc,
    /// Build or serve the generated bilingual Astro + Starlight documentation site (`target/book`)
    Book {
        /// Serve the bilingual site (`/relega/` EN and `/relega/ru/` RU) locally with automatic rebuilds
        #[arg(long)]
        serve: bool,
        /// Port to bind when `--serve` is enabled
        #[arg(long, default_value_t = 3000)]
        port: u16,
        /// Open the built or served site in the default browser
        #[arg(long)]
        open: bool,
        /// Also build workspace rustdoc and bundle it under `target/book/rustdoc`
        #[arg(long)]
        with_api: bool,
        /// Optional language to open (`en` or `ru`)
        #[arg(long, value_enum)]
        lang: Option<BookLangArg>,
    },
    /// Run TLA+ / TLC formal model checking on `specs/tla/` (with optional `--trace` and `--deep`)
    Tla {
        /// Also export real Rust NDJSON traces and verify TLA+ `TraceSpec` refinement via TLC
        #[arg(long)]
        trace: bool,
        /// Run deep exhaustive multi-hour 5-voter `3to5`/`5to3` (`MaxCrashes=2`, `Ops={op1,op2}`) configs
        #[arg(long)]
        deep: bool,
    },
    /// Run release-mode benchmarks (internal, scenarios, cluster, dispatch, or all)
    Bench {
        #[command(subcommand)]
        suite: Option<BenchSuite>,
    },
    /// Launch the interactive ratatui BEAM-Observer TUI (`relega-observer`)
    Inspect {
        /// Arguments forwarded directly to `relega-observer` (e.g. `--demo`, `--url http://127.0.0.1:9091`)
        #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
        args: Vec<String>,
    },
    /// Run lint, workspace tests, and strict rustdoc checks
    Check,
}

#[derive(Clone, Copy, Debug, ValueEnum, PartialEq, Eq)]
enum BookLangArg {
    En,
    Ru,
}

#[derive(Clone, Copy, Debug, Subcommand, PartialEq, Eq)]
pub(crate) enum BenchSuite {
    /// Run internal Relega subsystem microbenchmarks (I1..I9)
    Internal,
    /// Run end-to-end Telegram bot scenarios (S1..S6) against local mock Bot API
    Scenarios,
    /// Run cluster actor scale, isolation, and auto-migration benchmarks
    Cluster,
    /// Run static dispatch Future-size and latency probe
    Dispatch,
    /// Run internal, scenarios, dispatch, and cluster benchmarks in sequence
    All,
}

#[derive(Clone, Copy, Debug, Subcommand, PartialEq, Eq)]
enum TestSuite {
    /// Test the generated Bot API types and serde codecs (`relega-telegram-types`)
    Types,
    /// Test the native Discord stack crates (`relega-discord-*`)
    Discord,
    /// Test the standalone Telegram Bot API client.
    Client,
    /// Test shared HTTP policy and the reqwest and ureq adapters against local endpoints.
    Http,
    /// Exercise portable events, the WebSocket server and the shared Telegram scene.
    Agents,
    /// Test the Tokio chat registry and polling driver.
    Runtime,
    /// Simulate replica failures and test distributed chat transitions without Tokio.
    Cluster,
    /// Test the offline conversation DSL and examples using it.
    Testing,
    /// Build and run the standalone external Echo consumer outside the workspace.
    Consumer,
    /// Test the framework core (`relega-core`)
    Core,
    /// Test the automation harness, graph rules, style checks, and codegen (`xtask`)
    Xtask,
    /// Run real-server backend verification suites (PostgreSQL, Redis, and Valkey)
    Backends,
}

fn main() -> Result<ExitCode> {
    let cli = Cli::parse();
    run(cli)
}

pub(crate) fn root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("xtask lives inside the workspace")
}

fn run(cli: Cli) -> Result<ExitCode> {
    let Some(subcommand) = cli.command else {
        Cli::command().print_help().into_diagnostic()?;
        println!();
        return Ok(ExitCode::SUCCESS);
    };
    match subcommand {
        CliCommand::Graph => graph::check()?,
        CliCommand::Codegen { check } => {
            let mode = if check {
                CodegenMode::Check
            } else {
                CodegenMode::Write
            };
            codegen::run(root(), mode)?;
        }
        CliCommand::DiscordCodegen { check } => {
            let mode = if check {
                CodegenMode::Check
            } else {
                CodegenMode::Write
            };
            discord_codegen::run(root(), mode)?;
        }
        CliCommand::ApiCheck => api_check::check(root())?,
        CliCommand::DiscordApiCheck => discord_api_check::check(root())?,
        CliCommand::ApiDiff { old, new } => {
            let old = old.unwrap_or_else(|| root().join("codegen/telegram/snapshots/10.4.json"));
            let new = new.unwrap_or_else(|| root().join("codegen/telegram/api.json"));
            api_diff::run(&old, &new)?;
        }
        CliCommand::DiscordApiDiff { old, new } => discord_api_diff::run(&old, &new, root())?,
        CliCommand::DiscordApiWatch => discord_api_check::watch(root())?,
        CliCommand::ApiWatch => api_watch::run(root())?,
        CliCommand::Style { fix } => style::run(root(), fix)?,
        CliCommand::Lint => lint()?,
        CliCommand::Test { suite } => run_test_suite(suite)?,
        CliCommand::Doc => doc()?,
        CliCommand::Book {
            serve,
            port,
            open,
            with_api,
            lang,
        } => {
            let lang = lang.map(|l| match l {
                BookLangArg::En => book::BookLang::En,
                BookLangArg::Ru => book::BookLang::Ru,
            });
            let mode = if serve {
                book::BookMode::Serve { port }
            } else {
                book::BookMode::Build
            };
            book::run(
                root(),
                book::BookOptions {
                    mode,
                    open,
                    with_api,
                    lang,
                },
            )?;
        }
        CliCommand::Tla { trace, deep } => tla::run(root(), trace, deep)?,
        CliCommand::Bench { suite } => bench::run(suite)?,
        CliCommand::Inspect { args } => {
            let mut cmd_args = vec![
                String::from("run"),
                String::from("-p"),
                String::from("relega-observer"),
                String::from("--bin"),
                String::from("relega-observer"),
                String::from("--"),
            ];
            cmd_args.extend(args);
            let refs: Vec<&str> = cmd_args.iter().map(String::as_str).collect();
            cargo(&refs)?;
        }
        CliCommand::Check => check()?,
    }
    Ok(ExitCode::SUCCESS)
}

#[expect(
    clippy::too_many_lines,
    reason = "runs lint, full workspace tests, opt-in feature matrix tests, and strict rustdoc"
)]
fn check() -> Result<()> {
    lint()?;
    cargo(&["test", "--workspace", "--locked"])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-core",
        "--features",
        "cbor-fixtures",
        "--test",
        "cbor_wire",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-room",
        "--features",
        "cbor-fixtures",
        "--test",
        "cbor_device",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-flow",
        "--no-default-features",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-flow",
        "--features",
        "dialog",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-testing",
        "--features",
        "dialog",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-i18n",
        "--no-default-features",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-i18n",
        "--features",
        "telegram",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega",
        "--features",
        "regex",
        "--test",
        "routing_and_middleware",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-webrooms",
        "-p",
        "relega-discord-example",
        "--features",
        "durable",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-axum",
        "--no-default-features",
        "--features",
        "discord",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-discord-cache",
        "--features",
        "storage",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-flow",
        "--features",
        "discord-dialog",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-i18n",
        "--features",
        "discord",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-testing",
        "--features",
        "discord",
    ])?;
    doc()
}

#[expect(
    clippy::too_many_lines,
    reason = "declarative dispatch across all workspace test suites"
)]
fn run_test_suite(suite: Option<TestSuite>) -> Result<()> {
    match suite {
        None => cargo(&["test", "--workspace", "--locked"]),
        Some(TestSuite::Types) => cargo(&["test", "--locked", "-p", "relega-telegram-types"]),
        Some(TestSuite::Discord) => {
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega-discord-types",
                "-p",
                "relega-discord-client",
                "-p",
                "relega-discord-ratelimit",
                "-p",
                "relega-discord-http",
                "-p",
                "relega-discord-reqwest",
                "-p",
                "relega-discord-ureq",
                "-p",
                "relega-discord-gateway",
                "-p",
                "relega-discord-cache",
                "-p",
                "relega-discord-voice",
                "-p",
                "relega-discord-activities",
                "-p",
                "relega-cluster-discord",
                "-p",
                "relega-discord",
                "-p",
                "relega-discord-example",
                "-p",
                "relega-omni",
                "-p",
                "relega-omnichannel-example",
            ])?;
            cargo(&["test", "--locked", "-p", "relega-omni", "--all-features"])?;
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega-testing",
                "--features",
                "omni",
                "--test",
                "omni_conversation",
            ])?;
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega-axum",
                "--no-default-features",
                "--features",
                "discord",
            ])?;
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega-flow",
                "--no-default-features",
                "--features",
                "discord-dialog",
            ])?;
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega-i18n",
                "--no-default-features",
                "--features",
                "discord",
            ])?;
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega-testing",
                "--features",
                "discord",
            ])
        }
        Some(TestSuite::Client) => cargo(&[
            "test",
            "--locked",
            "-p",
            "relega-telegram-client",
            "--features",
            "serde-deserialize",
        ]),
        Some(TestSuite::Http) => cargo(&[
            "test",
            "--locked",
            "-p",
            "relega-telegram-http",
            "-p",
            "relega-telegram-reqwest",
            "-p",
            "relega-telegram-ureq",
        ]),
        Some(TestSuite::Agents) => run_agents_suite(),
        Some(TestSuite::Runtime) => cargo(&["test", "--locked", "-p", "relega-tokio"]),
        Some(TestSuite::Cluster) => {
            cargo(&["test", "--locked", "-p", "relega-cluster"])?;
            cargo(&["test", "--locked", "-p", "relega-cluster-net"])?;
            cargo(&["test", "--locked", "-p", "relega-cluster-store"])?;
            cargo(&["test", "--locked", "-p", "relega-cluster-telegram"])?;
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega",
                "--no-default-features",
                "--test",
                "distributed_chats",
            ])
        }
        Some(TestSuite::Testing) => {
            cargo(&["test", "--locked", "-p", "relega-testing"])?;
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega-testing",
                "--features",
                "tokio",
            ])?;
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega-testing",
                "--features",
                "dialog",
            ])?;
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega",
                "--features",
                "regex",
                "--test",
                "routing_and_middleware",
                "--test",
                "reactions_and_api",
            ])?;
            cargo(&[
                "test",
                "--locked",
                "-p",
                "relega",
                "--test",
                "dsl",
                "--test",
                "scenes",
                "--test",
                "updates",
                "--test",
                "replies_and_keyboards",
                "--test",
                "compile_fail",
                "--test",
                "dispatch_cost",
            ])
        }
        Some(TestSuite::Consumer) => consumer::run(root()),
        Some(TestSuite::Core) => cargo(&[
            "test",
            "--locked",
            "-p",
            "relega-telegram-types",
            "-p",
            "relega-core",
        ]),
        Some(TestSuite::Xtask) => cargo(&["test", "--locked", "-p", "xtask"]),
        Some(TestSuite::Backends) => backends::run(),
    }
}

fn run_agents_suite() -> Result<()> {
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-core",
        "--no-default-features",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-tokio",
        "--no-default-features",
        "--test",
        "events",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-room",
        "-p",
        "relega-cluster",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-core",
        "--features",
        "cbor-fixtures",
        "--test",
        "cbor_wire",
    ])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-room",
        "--features",
        "cbor-fixtures",
        "--test",
        "cbor_device",
    ])?;
    cargo(&["test", "--locked", "-p", "relega-device"])?;
    cargo(&["test", "--locked", "-p", "relega-webchat"])?;
    cargo(&["test", "--locked", "-p", "relega-webrooms"])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-webrooms",
        "--features",
        "durable",
    ])?;
    cargo(&["test", "--locked", "-p", "relega-discord-example"])?;
    cargo(&[
        "test",
        "--locked",
        "-p",
        "relega-discord-example",
        "--features",
        "durable",
    ])?;
    cargo(&[
        "test", "--locked", "-p", "relega", "--test", "dsl", "--test", "scenes",
    ])
}

fn lint() -> Result<()> {
    graph::check()?;
    api_check::check(root())?;
    discord_api_check::check(root())?;
    codegen::run(root(), CodegenMode::Check)?;
    discord_codegen::run(root(), CodegenMode::Check)?;
    style::check(root())?;
    cargo(&["fmt", "--all", "--", "--check"])?;
    for package in [
        "relega",
        "relega-core",
        "relega-discord-client",
        "relega-discord-ratelimit",
        "relega-discord-gateway",
        "relega-discord-voice",
        "relega-omni",
        "relega-flow",
        "relega-i18n",
        "relega-testing",
        "relega-tokio",
        "relega-webchat",
        "relega-webrooms",
        "relega-discord-example",
    ] {
        cargo(&["check", "--locked", "-p", package, "--no-default-features"])?;
    }
    for feature in [
        "telegram",
        "discord",
        "discord-voice",
        "discord-lavalink",
        "discord-activities",
        "omni",
        "omni-telegram",
        "omni-discord",
        "omni-web",
        "omni-i18n",
        "omni-telegram-runner",
        "omni-discord-runner",
        "omni-runners",
        "omni-all",
        "web",
        "regex",
        "flow",
        "dialog",
        "i18n",
        "webapp",
        "tokio",
        "axum",
        "ureq",
    ] {
        cargo(&[
            "check",
            "--locked",
            "-p",
            "relega",
            "--no-default-features",
            "--features",
            feature,
        ])?;
    }
    cargo(&[
        "check",
        "--locked",
        "-p",
        "relega-axum",
        "--no-default-features",
        "--features",
        "discord",
    ])?;
    cargo(&[
        "clippy",
        "--workspace",
        "--all-targets",
        "--all-features",
        "--locked",
        "--",
        "-D",
        "warnings",
    ])?;
    cargo(&["machete"])?;
    cargo(&["deny", "check"])?;
    Ok(())
}

fn doc() -> Result<()> {
    let mut flags = env::var("RUSTDOCFLAGS").unwrap_or_default();
    if !flags.is_empty() {
        flags.push(' ');
    }
    flags.push_str("-D warnings");
    for args in [
        &["doc", "--workspace", "--no-deps", "--locked"][..],
        &[
            "doc",
            "--locked",
            "--no-deps",
            "--no-default-features",
            "-p",
            "relega-core",
            "-p",
            "relega-tokio",
            "-p",
            "relega-telegram-client",
            "-p",
            "relega-discord-types",
            "-p",
            "relega-discord-client",
            "-p",
            "relega-discord-ratelimit",
            "-p",
            "relega-i18n",
            "-p",
            "relega-flow",
        ],
        &[
            "doc",
            "--locked",
            "--no-deps",
            "-p",
            "relega-flow",
            "--features",
            "dialog",
        ],
        &[
            "doc",
            "--locked",
            "--no-deps",
            "-p",
            "relega-testing",
            "--features",
            "dialog",
        ],
        &[
            "doc",
            "--locked",
            "--no-deps",
            "-p",
            "relega",
            "--no-default-features",
            "--features",
            "dialog,i18n,webapp",
        ],
        &[
            "doc",
            "--locked",
            "--no-deps",
            "-p",
            "relega-telegram-webapp",
        ],
    ] {
        cargo_doc(&flags, args)?;
    }
    Ok(())
}

fn cargo_doc(flags: &str, args: &[&str]) -> Result<()> {
    eprintln!("+ RUSTDOCFLAGS={flags:?} cargo {}", args.join(" "));
    let status = command()
        .env("RUSTDOCFLAGS", flags)
        .args(args)
        .status()
        .into_diagnostic()
        .wrap_err("failed to start cargo doc")?;
    if !status.success() {
        bail!("cargo {} failed ({status})", args.join(" "));
    }
    Ok(())
}

pub(crate) fn command() -> Command {
    let mut cargo = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    // `cargo run -p xtask` exports `CARGO_PKG_NAME`; third-party subcommands such as
    // `cargo-machete` use its presence to detect `cargo run` and skip stripping their
    // subcommand name from argv.
    cargo.env_remove("CARGO_PKG_NAME");
    cargo.current_dir(root());
    cargo
}

fn cargo(args: &[&str]) -> Result<()> {
    let line = args.join(" ");
    eprintln!("+ cargo {line}");
    let status = command()
        .args(args)
        .status()
        .into_diagnostic()
        .wrap_err_with(|| format!("cannot start cargo ({line})"))?;
    if !status.success() {
        bail!("cargo {line} failed ({status})");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::error::Result as ClapResult;
    use pretty_assertions::assert_eq;

    fn parse(args: &[&str]) -> ClapResult<Cli> {
        let mut command_line = vec!["cargo relega"];
        command_line.extend_from_slice(args);
        Cli::try_parse_from(command_line)
    }

    #[test]
    fn rejects_unknown_subcommands_and_extra_flags() {
        for bad in [
            &["codegen", "--force"][..],
            &["graph", "--fix"],
            &["lint", "--allow-dirty"],
            &["test", "postgres"],
            &["deploy"],
        ] {
            assert!(parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn parses_expected_subcommands_and_flags() {
        assert_eq!(parse(&[]).expect("empty args").command, None);
        assert_eq!(
            parse(&["graph"]).expect("graph").command,
            Some(CliCommand::Graph)
        );
        assert_eq!(
            parse(&["codegen"]).expect("codegen").command,
            Some(CliCommand::Codegen { check: false })
        );
        assert_eq!(
            parse(&["codegen", "--check"])
                .expect("codegen check")
                .command,
            Some(CliCommand::Codegen { check: true })
        );
        assert_eq!(
            parse(&["api-check"]).expect("api-check").command,
            Some(CliCommand::ApiCheck)
        );
        assert_eq!(
            parse(&["api-diff"]).expect("api-diff").command,
            Some(CliCommand::ApiDiff {
                old: None,
                new: None,
            })
        );
        assert_eq!(
            parse(&["api-watch"]).expect("api-watch").command,
            Some(CliCommand::ApiWatch)
        );
        assert_eq!(
            parse(&["style"]).expect("style").command,
            Some(CliCommand::Style { fix: false })
        );
        assert_eq!(
            parse(&["style", "--fix"]).expect("style fix").command,
            Some(CliCommand::Style { fix: true })
        );
        assert_eq!(
            parse(&["lint"]).expect("lint").command,
            Some(CliCommand::Lint)
        );
        assert_eq!(
            parse(&["test"]).expect("test").command,
            Some(CliCommand::Test { suite: None })
        );
        assert_eq!(parse(&["doc"]).expect("doc").command, Some(CliCommand::Doc));
        assert_eq!(
            parse(&["book"]).expect("book").command,
            Some(CliCommand::Book {
                serve: false,
                port: 3000,
                open: false,
                with_api: false,
                lang: None,
            })
        );
        assert_eq!(
            parse(&["book", "--serve", "--port", "4000", "--lang", "ru"])
                .expect("book ru")
                .command,
            Some(CliCommand::Book {
                serve: true,
                port: 4000,
                open: false,
                with_api: false,
                lang: Some(BookLangArg::Ru),
            })
        );
        assert_eq!(
            parse(&["bench"]).expect("bench").command,
            Some(CliCommand::Bench { suite: None })
        );
        assert_eq!(
            parse(&["bench", "internal"])
                .expect("bench internal")
                .command,
            Some(CliCommand::Bench {
                suite: Some(BenchSuite::Internal),
            })
        );
        assert_eq!(
            parse(&["bench", "scenarios"])
                .expect("bench scenarios")
                .command,
            Some(CliCommand::Bench {
                suite: Some(BenchSuite::Scenarios),
            })
        );
        assert_eq!(
            parse(&["check"]).expect("check").command,
            Some(CliCommand::Check)
        );
    }

    #[test]
    fn parses_tla_subcommand_flags() {
        assert_eq!(
            parse(&["tla"]).expect("tla").command,
            Some(CliCommand::Tla {
                trace: false,
                deep: false,
            })
        );
        assert_eq!(
            parse(&["tla", "--trace", "--deep"])
                .expect("tla flags")
                .command,
            Some(CliCommand::Tla {
                trace: true,
                deep: true,
            })
        );
    }

    #[test]
    fn parses_discord_subcommands() {
        assert_eq!(
            parse(&["discord-codegen"])
                .expect("discord-codegen")
                .command,
            Some(CliCommand::DiscordCodegen { check: false })
        );
        assert_eq!(
            parse(&["discord-codegen", "--check"])
                .expect("discord-codegen check")
                .command,
            Some(CliCommand::DiscordCodegen { check: true })
        );
        assert_eq!(
            parse(&["discord-api-check"])
                .expect("discord-api-check")
                .command,
            Some(CliCommand::DiscordApiCheck)
        );
    }

    #[test]
    fn parses_test_suite_subcommands() {
        for (name, expected) in [
            ("types", TestSuite::Types),
            ("discord", TestSuite::Discord),
            ("client", TestSuite::Client),
            ("http", TestSuite::Http),
            ("agents", TestSuite::Agents),
            ("runtime", TestSuite::Runtime),
            ("cluster", TestSuite::Cluster),
            ("testing", TestSuite::Testing),
            ("consumer", TestSuite::Consumer),
            ("core", TestSuite::Core),
            ("xtask", TestSuite::Xtask),
            ("backends", TestSuite::Backends),
        ] {
            assert_eq!(
                parse(&["test", name]).expect(name).command,
                Some(CliCommand::Test {
                    suite: Some(expected),
                })
            );
        }
    }
}
