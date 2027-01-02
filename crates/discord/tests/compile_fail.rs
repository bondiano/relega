//! Compile-fail diagnostic checks verifying that Discord compile-time DSLs reject
//! invalid signatures, modal fields, parameter orders, and component IDs at `rustc`
//! compile time with exact source-line pointers and actionable fix hints, plus
//! pre-send dynamic `custom_id` length validation.

use std::env;
use std::error::Error;
use std::fmt;
use std::fs;
use std::future::{Future, ready};
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use relega_discord::cache::{CacheConfig, InMemoryCache};
use relega_discord::client::{Client, PreparedRequest, RawResponse, Transport};
use relega_discord::prelude::*;
use relega_discord::types::components::{
    ActionRowChild, MessageComponent, action_row, button, modal,
};
use relega_discord::types::models::ButtonStyleTypes;
use serde_json::{Value, json};

struct Diagnostic {
    message: String,
    rendered: String,
    primary_lines: Vec<u64>,
}

fn line_of(code: &str, marker: &str) -> u64 {
    let idx = code
        .lines()
        .position(|line| line.contains(marker))
        .unwrap_or_else(|| panic!("marker `{marker}` not found in snippet"));
    u64::try_from(idx + 1).expect("line number fits in u64")
}

fn parse_rustc_errors(stdout: &str) -> Vec<Diagnostic> {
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
    errors
}

fn assert_discord_compile_fail(
    case_name: &str,
    code: &str,
    expected_marker: &str,
    expected_hints: &[&str],
) {
    let expected_line = line_of(code, expected_marker);
    let manifest_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    let workspace_root = manifest_dir
        .parent()
        .and_then(Path::parent)
        .expect("workspace root");
    let scratch = workspace_root
        .join("target")
        .join("discord-compile-fail")
        .join(case_name);
    let _ = fs::remove_dir_all(&scratch);
    fs::create_dir_all(scratch.join("src")).expect("create scratch dir");

    let discord_path = manifest_dir.display();
    let types_path = workspace_root
        .join("crates/discord-types")
        .display()
        .to_string();
    let manifest = format!(
        "[package]\n\
         name = \"discord_cf_{case_name}\"\n\
         version = \"0.1.0\"\n\
         edition = \"2024\"\n\
         \n\
         [workspace]\n\
         \n\
         [dependencies]\n\
         relega-discord = {{ path = \"{discord_path}\", default-features = false }}\n\
         relega-discord-types = {{ path = \"{types_path}\" }}\n\
         serde_json = \"1\"\n"
    );
    fs::write(scratch.join("Cargo.toml"), manifest).expect("write Cargo.toml");
    let lock = workspace_root.join("Cargo.lock");
    if lock.exists() {
        let _ = fs::copy(&lock, scratch.join("Cargo.lock"));
    }
    fs::write(scratch.join("src/lib.rs"), code).expect("write lib.rs");

    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["check", "--offline", "--message-format=json"])
        .current_dir(&scratch)
        .env(
            "CARGO_TARGET_DIR",
            workspace_root.join("target/discord-compile-fail/target"),
        )
        .output()
        .expect("run cargo check");
    assert!(
        !output.status.success(),
        "expected `{case_name}` to fail compilation, but it succeeded!\nstderr:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );

    let errors = parse_rustc_errors(&String::from_utf8_lossy(&output.stdout));
    assert!(
        !errors.is_empty(),
        "case `{case_name}` failed without structured rustc errors:\n{}",
        String::from_utf8_lossy(&output.stderr)
    );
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
        "case `{case_name}`: expected primary diagnostic on line {expected_line} (`{expected_marker}`), got lines {:?}\n{combined}",
        errors.iter().map(|d| &d.primary_lines).collect::<Vec<_>>()
    );
    for hint in expected_hints {
        assert!(
            combined.contains(hint),
            "case `{case_name}`: expected diagnostic containing `{hint}`, got:\n{combined}"
        );
    }
}

#[test]
#[expect(
    clippy::too_many_lines,
    reason = "consolidated Discord B02 compile-fail matrix covering signatures, modals, parameter order, and custom_id limits"
)]
fn discord_dsl_compile_fail_diagnostics() {
    assert_discord_compile_fail(
        "slash_wrong_handler_signature",
        r"
use std::sync::Arc;
use relega_discord::client::Transport;
use relega_discord::prelude::*;
pub struct NotSlash;
pub fn build<T: Transport + 'static>() -> DiscordRouter<T> {
    DiscordRouter::new().slash(|_ctx: Arc<Ctx<T>>, _cmd: NotSlash| async move { Ok(()) }) // BAD_SLASH_SIG
}
",
        "BAD_SLASH_SIG",
        &[
            "does not implement `SlashCommands`",
            "derive `SlashCommands`",
        ],
    );

    assert_discord_compile_fail(
        "nested_container",
        r#"
use relega_discord::ui;
pub fn bad() {
    let _ = ui! {
        container {
            container { // BAD_NESTED
                text("forbidden")
            }
        }
    };
}
"#,
        "BAD_NESTED",
        &["forbids nesting a `container` inside another `container`"],
    );

    assert_discord_compile_fail(
        "required_after_optional",
        r#"
use relega_discord::SlashCommands;
#[derive(SlashCommands)]
pub enum BadCmd {
    #[command(description = "Wrong order")]
    Run {
        opt: Option<String>,
        req: String, // BAD_REQ_OPT
    },
}
"#,
        "BAD_REQ_OPT",
        &[
            "mandatory slash command options to appear before optional",
            "move this required field above optional fields",
        ],
    );

    assert_discord_compile_fail(
        "invalid_slash_name",
        r#"
use relega_discord::SlashCommands;
#[derive(SlashCommands)]
pub enum BadName {
    #[command(name = "BadName!", description = "Nope")]
    Test, // BAD_SLASH_NAME
}
"#,
        "BAD_SLASH_NAME",
        &[
            "Discord slash command name must be 1..=32 lowercase",
            "rename the variant or set",
        ],
    );

    assert_discord_compile_fail(
        "modal_title_too_long",
        r#"
use relega_discord::DiscordModal;
#[derive(DiscordModal)]
#[modal(id = "m", title = "This modal title is definitely longer than forty five characters total")] // BAD_TITLE
pub struct LongTitle {
    field: String,
}
"#,
        "BAD_TITLE",
        &[
            "Discord modal `title` must be 1..=45 characters",
            "shorten `#[modal(title",
        ],
    );

    assert_discord_compile_fail(
        "modal_invalid_field_kind",
        r#"
use relega_discord::DiscordModal;
#[derive(DiscordModal)]
#[modal(id = "case_form", title = "Case")]
pub struct BadKindModal {
    #[field(kind = "dropdown")] // BAD_MODAL_KIND
    subject: String,
}
"#,
        "BAD_MODAL_KIND",
        &[
            "unsupported Discord modal field `kind`",
            "use \"text\", \"checkbox\", or \"color\"",
        ],
    );

    assert_discord_compile_fail(
        "modal_invalid_field_type",
        r#"
use std::path::PathBuf;
use relega_discord::DiscordModal;
#[derive(DiscordModal)]
#[modal(id = "case_form", title = "Case")]
pub struct BadTypeModal {
    attachment_path: PathBuf, // BAD_MODAL_TYPE
}
"#,
        "BAD_MODAL_TYPE",
        &[
            "cannot be decoded from a Discord modal",
            "implement `ModalFieldParse`",
        ],
    );

    assert_discord_compile_fail(
        "modal_min_exceeds_max",
        r#"
use relega_discord::DiscordModal;
#[derive(DiscordModal)]
#[modal(id = "case_form", title = "Case")]
pub struct BadRangeModal {
    #[field(min = 20, max = 10)] // BAD_MODAL_RANGE
    summary: String,
}
"#,
        "BAD_MODAL_RANGE",
        &["`min` cannot exceed `max`", "swap or tighten"],
    );

    assert_discord_compile_fail(
        "custom_id_separator_in_prefix",
        r#"
use relega_discord::CustomId;
#[derive(CustomId)]
#[custom_id(prefix = "bad:prefix", separator = ":")] // BAD_CID_SEP
pub struct BadCid;
"#,
        "BAD_CID_SEP",
        &[
            "`prefix` in `#[custom_id(...)]` cannot contain the separator",
            "remove the separator from `prefix`",
        ],
    );

    assert_discord_compile_fail(
        "custom_id_static_overflow",
        r#"
use relega_discord::CustomId;
#[derive(CustomId)]
#[custom_id(prefix = "extremely_long_discord_custom_id_prefix_that_fills_nearly_the_entire_one_hundred_byte_limit")]
pub enum HugeCid {
    ConfirmEscalationAction, // BAD_CID_LEN
}
"#,
        "BAD_CID_LEN",
        &["exceeds Discord's 100-byte limit", "shorten `prefix`"],
    );
}

#[derive(Clone, Default)]
struct CountingTransport {
    sent: Arc<AtomicUsize>,
}

#[derive(Debug)]
struct DummyErr;

impl fmt::Display for DummyErr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("dummy")
    }
}

impl Error for DummyErr {}

impl Transport for CountingTransport {
    type Error = DummyErr;

    fn send(
        &self,
        _req: PreparedRequest,
    ) -> impl Future<Output = Result<RawResponse, Self::Error>> {
        self.sent.fetch_add(1, Ordering::SeqCst);
        ready(Ok(RawResponse {
            status: 204,
            body: Vec::new(),
        }))
    }
}

#[derive(SlashCommands)]
enum SupportCmd {
    #[command(description = "Open a support case")]
    Case {
        #[arg(description = "Topic")]
        topic: String,
    },
}

#[derive(CustomId)]
#[custom_id(prefix = "case")]
enum CaseAction {
    Update { payload: String },
}

#[tokio::test]
async fn discord_inferred_command_registration_and_dynamic_custom_id_fail_before_send() {
    let transport = CountingTransport::default();
    let router = DiscordRouter::<CountingTransport>::new().slash(
        |_ctx: Arc<Ctx<CountingTransport>>, cmd: SupportCmd| async move {
            let SupportCmd::Case { topic } = cmd;
            let _ = topic;
            Ok(())
        },
    );
    assert_eq!(router.command_specs().len(), 1);
    assert_eq!(router.command_specs()[0].name, "case");
    assert_eq!(router.command_specs()[0].options[0].name, "topic");

    let oversized = CaseAction::Update {
        payload: "z".repeat(95),
    };
    assert!(matches!(
        oversized.encode(),
        Err(CustomIdError::TooLong(len)) if len > 100
    ));
    let fenced_overflow = FencedCustomId::new(
        CaseAction::Update {
            payload: "z".repeat(88),
        },
        42,
    );
    assert!(matches!(
        fenced_overflow.encode(),
        Err(CustomIdError::TooLong(len)) if len > 100
    ));

    let client = Arc::new(Client::new(transport.clone()));
    let cache = Arc::new(InMemoryCache::new(CacheConfig::default()));
    let env = InteractionEnvelope::from_json(&json!({
        "id": "1",
        "application_id": "2",
        "type": 2,
        "token": "tok",
        "channel_id": "3",
        "user": { "id": "4", "username": "alice", "bot": false },
        "data": { "id": "10", "name": "case", "type": 1 }
    }))
    .expect("valid interaction envelope");
    let ctx = Ctx::new(client, cache, env);

    let bad_v2 = vec![MessageComponent::ActionRow(action_row(vec![
        ActionRowChild::Button(button(ButtonStyleTypes::Primary, "b".repeat(101), "Click")),
    ]))];
    let v2_err = ctx
        .reply_v2(bad_v2, true)
        .await
        .expect_err("oversized dynamic button custom_id must fail before HTTP send");
    assert!(matches!(v2_err, CtxError::InvalidCustomId { len: 101 }));
    assert_eq!(
        transport.sent.load(Ordering::SeqCst),
        0,
        "reply_v2 must not touch HTTP transport when custom_id > 100 bytes"
    );

    let bad_modal = modal("m".repeat(101), "Case", Vec::new());
    let modal_err = ctx
        .show_modal(bad_modal)
        .await
        .expect_err("oversized dynamic modal custom_id must fail before HTTP send");
    assert!(matches!(modal_err, CtxError::InvalidCustomId { len: 101 }));
    assert_eq!(
        transport.sent.load(Ordering::SeqCst),
        0,
        "show_modal must not touch HTTP transport when custom_id > 100 bytes"
    );
}
