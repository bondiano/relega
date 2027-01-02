//! Tests for `relega new` project scaffolding and `relega doctor`.

use std::fs;
use std::path::Path;
use std::process::Command;

use pretty_assertions::assert_eq;
use relega_cli::{
    CheckStatus, CliError, DeployKit, OverwritePolicy, ProjectOptions, STARTER_MATRIX,
    StarterSupport, StorageBackend, TemplateKind, generate_project, run_doctor, starter_entry,
    starter_matrix, validate_project_name, validate_project_options,
};
use tempfile::tempdir;

#[test]
fn starter_matrix_covers_all_16_combinations_and_rejects_unsupported_before_writing() {
    let tmp = tempdir().expect("tempdir");
    assert_eq!(STARTER_MATRIX.len(), 16);
    assert_eq!(starter_matrix().len(), 16);

    for template in TemplateKind::ALL {
        for storage in StorageBackend::ALL {
            let entry = starter_entry(template, storage);
            assert_eq!(entry.template, template);
            assert_eq!(entry.storage, storage);
            match entry.support {
                StarterSupport::Supported {
                    offline_testable,
                    storage_crate,
                    expected_behavior,
                    ..
                } => {
                    assert!(!storage_crate.is_empty());
                    assert!(!expected_behavior.is_empty());
                    if matches!(storage, StorageBackend::Memory | StorageBackend::Sqlite) {
                        assert!(
                            offline_testable,
                            "{template:?} + {storage:?} must be offline testable"
                        );
                    }
                }
                StarterSupport::Unsupported { reason } => {
                    panic!("unexpected unsupported cell {template:?} + {storage:?}: {reason}");
                }
            }
        }
    }

    // Unsupported combination (`--template discord --slack`) must fail BEFORE creating any files.
    let bad = ProjectOptions {
        name: String::from("bad-discord"),
        template: TemplateKind::Discord,
        storage: StorageBackend::Sqlite,
        otel: false,
        mcp: false,
        voice: false,
        slack: true,
        sandbox: false,
        deploy: DeployKit::None,
        relega_version: String::from("0.4"),
        overwrite: OverwritePolicy::Refuse,
    };
    assert!(matches!(
        validate_project_options(&bad),
        Err(CliError::UnsupportedCombination {
            template: TemplateKind::Discord,
            storage: StorageBackend::Sqlite,
            ..
        })
    ));
    assert!(matches!(
        generate_project(tmp.path(), &bad),
        Err(CliError::UnsupportedCombination { .. })
    ));
    assert!(
        !tmp.path().join("bad-discord").exists(),
        "unsupported combination must not create target directory"
    );
}

#[test]
fn generates_all_16_matrix_combinations_with_wired_storage() {
    let tmp = tempdir().expect("tempdir");
    for template in TemplateKind::ALL {
        for storage in StorageBackend::ALL {
            let name = format!("app-{}-{}", template.as_str(), storage.as_str());
            let opts = ProjectOptions {
                name: name.clone(),
                template,
                storage,
                otel: false,
                mcp: false,
                voice: false,
                slack: false,
                sandbox: false,
                deploy: DeployKit::None,
                relega_version: String::from("0.4"),
                overwrite: OverwritePolicy::Refuse,
            };
            let created = generate_project(tmp.path(), &opts).expect("generate matrix cell");
            assert_eq!(created.files_written.len(), 4);
            let cargo_toml =
                fs::read_to_string(created.root.join("Cargo.toml")).expect("read Cargo.toml");
            let main_rs =
                fs::read_to_string(created.root.join("src/main.rs")).expect("read src/main.rs");
            match storage {
                StorageBackend::Memory => {
                    assert!(cargo_toml.contains("relega-storage"));
                    assert!(
                        main_rs.contains("MemoryStore") || main_rs.contains("MemoryDurableHost"),
                        "{name} did not wire memory storage"
                    );
                }
                StorageBackend::Sqlite => {
                    assert!(cargo_toml.contains("relega-sqlite"));
                    assert!(
                        main_rs.contains("SqliteStore::open")
                            || main_rs.contains("SqliteDurableHost::open"),
                        "{name} did not wire sqlite storage"
                    );
                }
                StorageBackend::Postgres => {
                    assert!(cargo_toml.contains("relega-postgres"));
                    assert!(
                        main_rs.contains("PostgresKvStore::connect")
                            || main_rs.contains("PostgresDurableHost::connect"),
                        "{name} did not wire postgres storage"
                    );
                }
                StorageBackend::Redis => {
                    assert!(cargo_toml.contains("relega-redis"));
                    assert!(
                        main_rs.contains("RedisKvStore::connect")
                            || main_rs.contains("RedisDurableHost::connect"),
                        "{name} did not wire redis storage"
                    );
                }
            }
            if template == TemplateKind::Discord {
                assert!(
                    !cargo_toml.contains("\"telegram\""),
                    "Discord starter must not enable telegram feature"
                );
            }
            let report = run_doctor(&created.root);
            assert!(
                !report.has_failures(),
                "doctor failed for {name}: {report:?}"
            );
        }
    }
}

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
#[ignore = "compiles four standalone projects against the local workspace"]
fn generated_starters_compile() {
    let tmp = tempdir().expect("tempdir");
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for template in ["telegram", "discord", "omni", "agent"] {
        let project = format!("guide-{template}");
        let status = Command::new(env!("CARGO_BIN_EXE_relega"))
            .current_dir(tmp.path())
            .args(["new", &project, "--template", template])
            .status()
            .expect("run generator");
        assert!(status.success(), "generate {template}");

        // Keep each starter's feature selection, but test the checkout without a network fetch.
        let manifest = tmp.path().join(&project).join("Cargo.toml");
        let cargo = fs::read_to_string(&manifest).expect("read generated manifest");
        let source = r#"git = "https://github.com/bondiano/relega.git""#;
        assert!(
            cargo.contains(source),
            "expected Git dependency for {template}"
        );
        let cargo = cargo
            .replace(
                &format!("relega-storage = {{ {source}"),
                &format!(
                    "relega-storage = {{ path = {:?}",
                    root.join("crates/storage")
                ),
            )
            .replace(
                &format!("relega-sqlite = {{ {source}"),
                &format!("relega-sqlite = {{ path = {:?}", root.join("crates/sqlite")),
            )
            .replace(
                &format!("relega-postgres = {{ {source}"),
                &format!(
                    "relega-postgres = {{ path = {:?}",
                    root.join("crates/postgres")
                ),
            )
            .replace(
                &format!("relega-redis = {{ {source}"),
                &format!("relega-redis = {{ path = {:?}", root.join("crates/redis")),
            )
            .replace(source, &format!("path = {root:?}"));
        fs::write(manifest, cargo).expect("use local Relega");
        let status = Command::new(env!("CARGO"))
            .current_dir(tmp.path().join(&project))
            .args(["check", "--offline", "--quiet"])
            .env("CARGO_TARGET_DIR", tmp.path().join("target"))
            .status()
            .expect("check generated project");
        assert!(status.success(), "compile {template}");
    }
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
            "impl OmniActor",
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
            slack: false,
            sandbox: false,
            deploy: DeployKit::None,
            relega_version: String::from("0.4"),
            overwrite: OverwritePolicy::Refuse,
        };
        let created = generate_project(tmp.path(), &opts).expect("generate project");
        assert_eq!(created.files_written.len(), 4);

        let cargo_toml =
            fs::read_to_string(created.root.join("Cargo.toml")).expect("read Cargo.toml");
        let main_rs =
            fs::read_to_string(created.root.join("src/main.rs")).expect("read src/main.rs");
        for line in cargo_toml.lines().filter(|line| line.starts_with("relega")) {
            assert!(
                line.contains(r#"git = "https://github.com/bondiano/relega.git", version = "0.4""#),
                "{name} uses a different source for {line}"
            );
        }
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

#[test]
fn generates_deploy_kits_for_docker_compose_and_kubernetes_statefulset() {
    let tmp = tempdir().expect("tempdir");
    let opts = ProjectOptions {
        name: String::from("prod-agent"),
        template: TemplateKind::Agent,
        storage: StorageBackend::Postgres,
        otel: true,
        mcp: true,
        voice: false,
        slack: true,
        sandbox: true,
        deploy: DeployKit::All,
        relega_version: String::from("0.3"),
        overwrite: OverwritePolicy::Refuse,
    };
    let created = generate_project(tmp.path(), &opts).expect("generate with deploy kits");
    assert!(created.root.join("Dockerfile").exists());
    assert!(created.root.join(".dockerignore").exists());
    assert!(created.root.join("docker-compose.yml").exists());
    assert!(created.root.join("deploy/prometheus.yml").exists());
    assert!(created.root.join("deploy/k8s/statefulset.yaml").exists());
    assert!(created.root.join("deploy/k8s/service.yaml").exists());
    assert!(created.root.join("deploy/k8s/pdb.yaml").exists());

    let cargo_toml = fs::read_to_string(created.root.join("Cargo.toml")).expect("Cargo.toml");
    assert!(cargo_toml.contains("omni-slack"));
    assert!(cargo_toml.contains("sandbox"));
    assert!(cargo_toml.contains("version = \"0.3\""));

    let compose =
        fs::read_to_string(created.root.join("docker-compose.yml")).expect("docker-compose.yml");
    assert!(compose.contains("pgvector/pgvector:pg17"));
    assert!(compose.contains("jaegertracing/jaeger"));
    let readme = fs::read_to_string(created.root.join("README.md")).expect("README.md");
    let (setup, _) = readme
        .split_once("docker compose up")
        .expect("Compose instructions");
    assert!(setup.contains("test -f .env || cp .env.example .env"));

    let sts = fs::read_to_string(created.root.join("deploy/k8s/statefulset.yaml"))
        .expect("statefulset.yaml");
    assert!(sts.contains("/_relega/cluster/drain"));
    assert!(sts.contains("prod-agent-0.prod-agent-headless.default.svc.cluster.local:7000"));
    assert!(sts.contains("/healthz"));
    assert!(sts.contains("/readyz"));
}
