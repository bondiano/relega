//! Tests for `relega new` project scaffolding and `relega doctor`.

use std::fs;

use pretty_assertions::assert_eq;
use relega_cli::{
    CheckStatus, CliError, OverwritePolicy, ProjectOptions, StorageBackend, TemplateKind,
    generate_project, run_doctor, validate_project_name,
};
use tempfile::tempdir;

#[test]
fn validates_project_names_and_blocks_traversal() {
    assert!(validate_project_name("my-agent_1").is_ok());
    assert!(matches!(
        validate_project_name("../evil"),
        Err(CliError::InvalidProjectName(_))
    ));
    assert!(matches!(
        validate_project_name("123bad"),
        Err(CliError::InvalidProjectName(_))
    ));
    assert!(matches!(
        validate_project_name(""),
        Err(CliError::InvalidProjectName(_))
    ));
}

#[test]
fn generates_all_four_templates_with_storage_and_addon_features() {
    let tmp = tempdir().expect("tempdir");

    let cases = [
        (
            "tg-bot",
            TemplateKind::Telegram,
            StorageBackend::Sqlite,
            true,
            false,
            false,
            "relega-sqlite",
            "polling_from_env",
        ),
        (
            "dc-bot",
            TemplateKind::Discord,
            StorageBackend::Redis,
            false,
            false,
            false,
            "relega-redis",
            "DiscordRouter::new()",
        ),
        (
            "omni-bot",
            TemplateKind::Omni,
            StorageBackend::Postgres,
            false,
            false,
            false,
            "relega-postgres",
            "OmniRouter",
        ),
        (
            "ai-agent",
            TemplateKind::Agent,
            StorageBackend::Sqlite,
            true,
            true,
            true,
            "voice-all",
            "DurableAgentRunner::new",
        ),
    ];

    for (name, template, storage, otel, mcp, voice, cargo_needle, main_needle) in cases {
        let opts = ProjectOptions {
            name: name.to_owned(),
            template,
            storage,
            otel,
            mcp,
            voice,
            relega_version: String::from("0.2"),
            overwrite: OverwritePolicy::Refuse,
        };
        let created = generate_project(tmp.path(), &opts).expect("generate project");
        assert_eq!(created.files_written.len(), 4);

        let cargo_toml =
            fs::read_to_string(created.root.join("Cargo.toml")).expect("read Cargo.toml");
        let main_rs =
            fs::read_to_string(created.root.join("src/main.rs")).expect("read src/main.rs");
        assert!(
            cargo_toml.contains(cargo_needle),
            "{name} Cargo.toml missing {cargo_needle}:\n{cargo_toml}"
        );
        assert!(
            main_rs.contains(main_needle),
            "{name} src/main.rs missing {main_needle}:\n{main_rs}"
        );

        // Overwrite without force must fail.
        assert!(matches!(
            generate_project(tmp.path(), &opts),
            Err(CliError::TargetExists(_))
        ));

        // Doctor checks the generated project cleanly!
        let report = run_doctor(&created.root);
        assert!(!report.has_failures(), "doctor failed: {report:?}");
        assert!(
            report
                .checks
                .iter()
                .any(|c| c.name == "relega-features" && c.status == CheckStatus::Ok)
        );
    }
}
