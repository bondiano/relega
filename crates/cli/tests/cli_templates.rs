//! Tests for `relega new` project scaffolding and `relega doctor`.

use std::fs;
use std::path::Path;
use std::process::Command;

use pretty_assertions::assert_eq;
use relega_cli::{
    CheckStatus, CliError, DeployKit, OverwritePolicy, ProjectOptions, StorageBackend,
    TemplateKind, generate_project, run_doctor, validate_project_name,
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
