//! Verify compiler diagnostic spans and custom hints at the registration site.
//!
//! Uses `cargo check --offline --message-format=json` against a tiny temporary crate
//! with a dedicated cache under `target/compile-fail-cache` so diagnostics are verified
//! without pinning full rustc prose or contending on the main workspace lock.

use std::env;
use std::fs;
use std::future::ready;
use std::path::PathBuf;
use std::process::{self, Command};
use std::sync::atomic::{AtomicUsize, Ordering};

use relega::BotCommands;
use relega::bot::{Bot, Change, Context, Plugin, Program, Provides};
use relega::telegram::keyboard::{InlineKeyboard, KeyboardError};
use relega::telegram::prelude::CallbackData;
use relega::telegram::router::{Command as RouterCommand, Router, command};
use serde_json::Value;

struct RegistrationDeps {
    prefix: &'static str,
}

impl Provides<&'static str> for RegistrationDeps {
    fn provide(&self) -> &&'static str {
        &self.prefix
    }
}

fn registration() -> impl Plugin<(), (), RegistrationDeps> {
    Router::new().on(command("start"), |_: RouterCommand| async {
        Ok(Change::Handled)
    })
}

struct Help;

impl Plugin<(), (), RegistrationDeps> for Help {
    fn handle(
        &self,
        _: Context<'_, (), RegistrationDeps>,
    ) -> impl Future<Output = Result<Change<()>, ()>> {
        ready(Ok(Change::Pass))
    }
}

#[test]
fn tuple_composition_infers_types_without_spelling_chain_types() {
    let deps = RegistrationDeps { prefix: "demo" };
    let _bot = Bot::new(deps).plugin((registration(), Help));
}

struct Diagnostic {
    message: String,
    rendered: String,
    primary_lines: Vec<u64>,
}

fn workspace_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

struct TempDir(PathBuf);

impl TempDir {
    fn new(label: &str) -> Self {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        let path = env::temp_dir().join(format!(
            "relega-compile-fail-{}-{}-{id}",
            process::id(),
            label
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).expect("create temp dir");
        Self(path)
    }

    fn path(&self) -> &PathBuf {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn compile_case_with_features(name: &str, features: &[&str], code: &str) -> Vec<Diagnostic> {
    let root = workspace_root();
    let temp = TempDir::new(name);
    let target_dir = root.join("target/compile-fail-cache");
    let features_list = features
        .iter()
        .map(|f| format!("{f:?}"))
        .collect::<Vec<_>>()
        .join(", ");
    let manifest = format!(
        r#"[package]
name = "compile_fail_{name}"
version = "0.1.0"
edition = "2024"

[dependencies]
relega = {{ path = {root:?}, default-features = false, features = [{features_list}] }}
"#
    );
    fs::write(temp.path().join("Cargo.toml"), manifest).expect("write manifest");
    let lock = root.join("Cargo.lock");
    if lock.exists() {
        let _ = fs::copy(&lock, temp.path().join("Cargo.lock"));
    }
    fs::create_dir_all(temp.path().join("src")).expect("create src");
    fs::write(temp.path().join("src/lib.rs"), code).expect("write lib.rs");

    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args([
            "check",
            "--offline",
            "--message-format=json",
            "--manifest-path",
        ])
        .arg(temp.path().join("Cargo.toml"))
        .env("CARGO_TARGET_DIR", &target_dir)
        .output()
        .expect("run cargo check");

    assert!(
        !output.status.success(),
        "case `{name}` unexpectedly compiled!\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut errors = Vec::new();
    for line in stdout.lines() {
        let Ok(msg) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if msg["reason"] != "compiler-message" {
            continue;
        }
        let diag = &msg["message"];
        if diag["level"] != "error" {
            continue;
        }
        let primary_lines = diag["spans"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|span| span["is_primary"] == true)
            .filter_map(|span| span["line_start"].as_u64())
            .collect();
        errors.push(Diagnostic {
            message: diag["message"].as_str().unwrap_or_default().to_owned(),
            rendered: diag["rendered"].as_str().unwrap_or_default().to_owned(),
            primary_lines,
        });
    }
    assert!(
        !errors.is_empty(),
        "case `{name}` failed without structured rustc errors:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
    errors
}

fn line_of(code: &str, marker: &str) -> u64 {
    let idx = code
        .lines()
        .position(|line| line.contains(marker))
        .unwrap_or_else(|| panic!("marker `{marker}` not found in snippet"));
    u64::try_from(idx + 1).expect("line number fits in u64")
}

fn assert_diagnostic(name: &str, code: &str, expected_marker: &str, expected_hints: &[&str]) {
    assert_diagnostic_with_features(name, &["telegram"], code, expected_marker, expected_hints);
}

fn assert_diagnostic_with_features(
    name: &str,
    features: &[&str],
    code: &str,
    expected_marker: &str,
    expected_hints: &[&str],
) {
    let expected_line = line_of(code, expected_marker);
    let errors = compile_case_with_features(name, features, code);
    let combined: String = errors
        .iter()
        .map(|d| format!("{}\n{}", d.message, d.rendered))
        .collect::<Vec<_>>()
        .join("\n---\n");

    let has_line = errors
        .iter()
        .any(|d| d.primary_lines.contains(&expected_line));
    assert!(
        has_line,
        "case `{name}`: expected primary diagnostic on line {expected_line} (`{expected_marker}`), got lines {:?}\n{combined}",
        errors.iter().map(|d| &d.primary_lines).collect::<Vec<_>>()
    );
    for hint in expected_hints {
        assert!(
            combined.contains(hint),
            "case `{name}`: expected diagnostic containing `{hint}`, got:\n{combined}"
        );
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "consolidated compile-fail diagnostic suite covering registration, grants, and webapp trust boundary"
)]
fn registration_compile_fail_diagnostics_point_to_call_site() {
    // 1. Missing service (`Provides<T>`).
    assert_diagnostic(
        "missing_service",
        r"
use relega::bot::{Bot, Change, Context, Plugin, Program, Provides};
struct Config;
struct Feature;
impl<D: Provides<Config> + Sync> Plugin<(), (), D> for Feature {
    async fn handle(&self, _: Context<'_, (), D>) -> Result<Change<()>, ()> {
        Ok(Change::Pass)
    }
}
pub fn build() {
    let _ = Bot::<(), (), _>::new(()).plugin(Feature); // REGISTER_HERE
}
",
        "REGISTER_HERE",
        &["do not provide", "Provides<Config>"],
    );

    // 2. `Grant<G>` handler without `.authorize(...)`.
    assert_diagnostic(
        "missing_grant",
        r#"
use relega::bot::{Change, Plugin};
use relega::telegram::router::{Command, Grant, Router, command};
struct Admin;
async fn clear(_: Command, _: Grant<Admin>) -> Result<Change<()>, ()> {
    Ok(Change::Handled)
}
pub fn build() -> impl Plugin<(), (), ()> {
    Router::new().on(command("clear"), clear) // REGISTER_HERE
}
"#,
        "REGISTER_HERE",
        &["Grant", "authorize"],
    );

    // 3. Photo handler registered on a text matcher.
    assert_diagnostic(
        "photo_instead_of_text",
        r"
use relega::bot::{Change, Plugin};
use relega::telegram::router::{Photo, Router, text};
async fn save_photo(_: Photo) -> Result<Change<()>, ()> {
    Ok(Change::Handled)
}
pub fn build() -> impl Plugin<(), (), ()> {
    Router::new().on(text, save_photo) // REGISTER_HERE
}
",
        "REGISTER_HERE",
        &["invalid handler for event"],
    );

    // 4. Mismatched error type at plugin registration.
    assert_diagnostic(
        "mismatched_error",
        r"
use relega::bot::{Bot, Change, Context, Plugin, Program};
pub struct ErrA;
pub struct ErrB;
struct Feature;
impl Plugin<(), ErrA, ()> for Feature {
    async fn handle(&self, _: Context<'_, (), ()>) -> Result<Change<()>, ErrA> {
        Ok(Change::Pass)
    }
}
pub fn build() {
    let _ = Bot::<(), ErrB, _>::new(()).plugin(Feature); // REGISTER_HERE
}
",
        "REGISTER_HERE",
        &["cannot install", "ErrB"],
    );

    // 5. Wrong event type when mixing Telegram plugin into a custom-event bot.
    assert_diagnostic(
        "wrong_event_type",
        r"
use relega::bot::{Bot, Change, Context, Plugin, Program};
struct CustomEvent;
struct TelegramOnly;
impl Plugin<(), (), ()> for TelegramOnly {
    async fn handle(&self, _: Context<'_, (), ()>) -> Result<Change<()>, ()> {
        Ok(Change::Pass)
    }
}
pub fn build() {
    let _ = Bot::<(), (), (), CustomEvent>::new(()).plugin(TelegramOnly); // REGISTER_HERE
}
",
        "REGISTER_HERE",
        &["cannot install"],
    );

    // 6. Mismatched session type at plugin registration.
    assert_diagnostic(
        "mismatched_session",
        r"
use relega::bot::{Bot, Change, Context, Plugin, Program};
pub struct SessionA;
pub struct SessionB;
struct Feature;
impl Plugin<SessionA, (), ()> for Feature {
    async fn handle(&self, _: Context<'_, SessionA, ()>) -> Result<Change<SessionA>, ()> {
        Ok(Change::Pass)
    }
}
pub fn build() {
    let _ = Bot::<SessionB, (), _>::new(()).plugin(Feature); // REGISTER_HERE
}
",
        "REGISTER_HERE",
        &["cannot install", "SessionB"],
    );

    // 7. Storing `Grant<T>` inside a session struct fails `Sync` bound.
    assert_diagnostic(
        "grant_in_session",
        r"
use relega::bot::{Bot, Change, Context, Plugin, Program};
use relega::router::Grant;
pub struct Admin;
pub struct BadSession {
    pub leaked: Option<Grant<Admin>>,
}
struct Feature;
impl Plugin<BadSession, (), ()> for Feature {
    async fn handle(&self, _: Context<'_, BadSession, ()>) -> Result<Change<BadSession>, ()> {
        Ok(Change::Pass)
    }
}
pub fn build() {
    let _ = Bot::<BadSession, (), _>::new(()).plugin(Feature); // REGISTER_HERE
}
",
        "REGISTER_HERE",
        &["Sync"],
    );

    // 8. Passing unverified `InitData` where `VerifiedInitData` is required fails.
    assert_diagnostic_with_features(
        "unverified_init_data",
        &["webapp"],
        r"
use relega::telegram::webapp::{InitData, VerifiedInitData};
fn protected(verified: &VerifiedInitData) -> i64 {
    verified.auth_date()
}
pub fn attempt(raw: &str) -> i64 {
    let unverified = InitData::parse(raw).unwrap();
    protected(&unverified) // TRUST_BOUNDARY_HERE
}
",
        "TRUST_BOUNDARY_HERE",
        &["VerifiedInitData", "InitData"],
    );
}

#[test]
fn scene_compile_fail_diagnostics_point_to_invalid_stage_and_variant_data() {
    // 1. Unknown stage in `impl_scene!`.
    assert_diagnostic(
        "unknown_stage",
        r"
use relega::bot::Change;
use relega::telegram::router::{Text, text};
use relega::{Scene, impl_scene};
#[derive(Scene)]
pub enum Form { Idle }
async fn on_text(_: Text) -> Result<Change<Form>, ()> { Ok(Change::Handled) }
pub fn build() {
    let _ = impl_scene! {
        Form {
            Idel => { text => on_text } // BAD_STAGE
        }
    };
}
",
        "BAD_STAGE",
        &["Idel"],
    );

    // 2. Wrong variant data in pure `impl_scene!`.
    assert_diagnostic(
        "wrong_variant_data",
        r#"
use relega::impl_scene;
use relega::scene::Transition::Stay;
pub enum Form { Idle, Confirm { name: String } }
impl_scene! {
    Form on &str => &'static str {
        Confirm { wrong_field } => { // BAD_VARIANT_DATA
            "yes" => Stay("ok"),
        },
    }
}
"#,
        "BAD_VARIANT_DATA",
        &["wrong_field"],
    );
}

#[test]
fn facade_isolation_compile_fail_blocks_telegram_leaks_at_root_and_core() {
    assert_diagnostic(
        "telegram_ctx_not_at_root",
        r"
use relega::Ctx; // NO_ROOT_CTX
pub fn check(_: Ctx) {}
",
        "NO_ROOT_CTX",
        &["unresolved import `relega::Ctx`"],
    );

    assert_diagnostic(
        "telegram_matcher_not_in_core_router",
        r"
use relega::core::router::text; // NO_CORE_TG_MATCHER
pub fn check() {
    let _ = text;
}
",
        "NO_CORE_TG_MATCHER",
        &["unresolved import `relega::core::router::text`"],
    );
}

#[derive(BotCommands)]
enum OrderMenuCmd {
    /// Open an order card
    Order(u64),
    /// Show help
    Help,
}

#[derive(CallbackData)]
#[callback(prefix = "ord")]
enum DynamicCallbackAction {
    Open { token: String },
}

#[test]
fn telegram_typed_commands_inferred_from_handler_arg_and_dynamic_callback_fails_before_send() {
    async fn handle_order(cmd: OrderMenuCmd) -> Result<Change<()>, String> {
        match cmd {
            OrderMenuCmd::Order(id) => {
                let _ = id;
            }
            OrderMenuCmd::Help => {}
        }
        Ok(Change::Handled)
    }

    let router = Router::<(), String, ()>::new().on_typed_commands(handle_order);
    let specs = router.metadata().commands;
    assert_eq!(specs.len(), 2);
    assert_eq!(specs[0].command, "order");
    assert_eq!(specs[1].command, "help");

    let oversized = DynamicCallbackAction::Open {
        token: "x".repeat(70),
    };
    assert!(matches!(
        oversized.pack(),
        Err(KeyboardError::CallbackDataTooLong { max: 64, .. })
    ));

    let mut wire_sends = 0_usize;
    let build_result = InlineKeyboard::builder()
        .callback_data("Open order", &oversized)
        .build();
    if build_result.is_ok() {
        wire_sends += 1;
    }
    assert!(matches!(
        build_result,
        Err(KeyboardError::CallbackDataTooLong { max: 64, .. })
    ));
    assert_eq!(
        wire_sends, 0,
        "oversized dynamic callback_data must fail before any wire send"
    );
}

#[test]
fn telegram_b02_dsl_compile_fail_diagnostics_point_to_source_line_with_fix_hints() {
    // 1. Bad handler signature on inferred `on_typed_commands` (not a `BotCommands` enum).
    assert_diagnostic(
        "telegram_typed_commands_bad_arg",
        r"
use relega::bot::{Change, Plugin};
use relega::telegram::router::Router;
struct NotCommands;
async fn bad(_cmd: NotCommands) -> Result<Change<()>, String> {
    Ok(Change::Handled)
}
pub fn build() -> impl Plugin<(), String, ()> {
    Router::new().on_typed_commands(bad) // BAD_TYPED_CMD
}
",
        "BAD_TYPED_CMD",
        &["does not implement `BotCommands`", "derive `BotCommands`"],
    );

    // 2. Required parameter placed after an optional `Option<T>` parameter in `BotCommands`.
    assert_diagnostic(
        "telegram_bot_commands_required_after_optional",
        r"
use relega::BotCommands;
#[derive(BotCommands)]
pub enum BadOrderCmd {
    Create(
        Option<String>,
        u64, // BAD_REQ_PARAM
    ),
}
",
        "BAD_REQ_PARAM",
        &[
            "required command arguments must precede optional",
            "move required parameters before any",
        ],
    );

    // 3. Static `CallbackData` prefix + variant name exceeding Telegram's 64-byte limit.
    assert_diagnostic(
        "telegram_callback_data_static_overflow",
        r#"
use relega::telegram::CallbackData;
#[derive(CallbackData)]
#[callback(prefix = "very_long_telegram_callback_namespace_prefix_order")]
pub enum HugeCallback {
    ConfirmOrderPaymentAction, // BAD_CALLBACK_SIZE
}
"#,
        "BAD_CALLBACK_SIZE",
        &["exceeds Telegram's 64-byte", "shorten `prefix`"],
    );
}
