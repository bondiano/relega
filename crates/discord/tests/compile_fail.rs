//! Compile-fail diagnostic checks verifying that Discord compile-time DSLs reject
//! invalid Discord protocol structures at `rustc` compile time.

use std::env;
use std::fs;
use std::path::Path;
use std::process::Command;

fn assert_discord_compile_fail(case_name: &str, code: &str, expected_diagnostic: &str) {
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
    fs::write(scratch.join("src/lib.rs"), code).expect("write lib.rs");

    let cargo = env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let output = Command::new(cargo)
        .args(["check", "--offline", "--color", "never"])
        .current_dir(&scratch)
        .env(
            "CARGO_TARGET_DIR",
            workspace_root.join("target/discord-compile-fail/target"),
        )
        .output()
        .expect("run cargo check");
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        !output.status.success(),
        "expected `{case_name}` to fail compilation, but it succeeded!\nstderr:\n{stderr}"
    );
    assert!(
        stderr.contains(expected_diagnostic),
        "expected diagnostic containing `{expected_diagnostic}` for `{case_name}`, got:\n{stderr}"
    );
}

#[test]
fn discord_dsl_compile_fail_diagnostics() {
    assert_discord_compile_fail(
        "nested_container",
        r#"
use relega_discord::ui;
pub fn bad() {
    let _ = ui! {
        container {
            container {
                text("forbidden")
            }
        }
    };
}
"#,
        "forbids nesting a `container` inside another `container`",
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
        req: String,
    },
}
"#,
        "mandatory slash command options to appear before optional",
    );

    assert_discord_compile_fail(
        "invalid_slash_name",
        r#"
use relega_discord::SlashCommands;
#[derive(SlashCommands)]
pub enum BadName {
    #[command(name = "BadName!", description = "Nope")]
    Test,
}
"#,
        "Discord slash command name must be 1..=32 lowercase",
    );

    assert_discord_compile_fail(
        "modal_title_too_long",
        r#"
use relega_discord::DiscordModal;
#[derive(DiscordModal)]
#[modal(id = "m", title = "This modal title is definitely longer than forty five characters total")]
pub struct LongTitle {
    field: String,
}
"#,
        "Discord modal `title` must be 1..=45 characters",
    );

    assert_discord_compile_fail(
        "custom_id_separator_in_prefix",
        r#"
use relega_discord::CustomId;
#[derive(CustomId)]
#[custom_id(prefix = "bad:prefix", separator = ":")]
pub struct BadCid;
"#,
        "`prefix` in `#[custom_id(...)]` cannot contain the separator",
    );
}
