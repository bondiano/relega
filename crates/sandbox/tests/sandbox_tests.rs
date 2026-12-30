//! Tests for `relega-sandbox`: policy validation, Docker/Podman CLI argument hardening,
//! real embedded `wasmtime` WASI execution (stdout, fuel exhaustion, memory cap), and
//! fail-closed HITL `SandboxAgentTool`.

use std::sync::Arc;
use std::time::Duration;

use pretty_assertions::assert_eq;
use relega_agent::{AgentTool, ToolApprovalPolicy, ToolContext};
use relega_omni::{ChannelPeer, OmniKey};
use relega_sandbox::{
    ContainerRuntime, ContainerSandbox, ContainerSandboxConfig, MountMode, NetworkPolicy,
    SandboxAgentTool, SandboxBackend, SandboxError, SandboxMount, SandboxPolicy, SandboxRequest,
    WasmSandbox,
};
use serde_json::json;

#[test]
fn container_sandbox_builds_hardened_docker_and_podman_arguments() {
    let cfg = ContainerSandboxConfig::new("alpine:3.21").with_runtime(ContainerRuntime::Podman);
    let sb = ContainerSandbox::new(cfg);

    let mut policy = SandboxPolicy::strict_read_only();
    policy.max_memory_bytes = 128 * 1024 * 1024;
    policy.max_cpu_millis = 500;
    policy.max_pids = 32;
    policy
        .mounts
        .push(SandboxMount::read_only("/tmp/in", "/workspace"));

    assert!(!policy.requires_hitl_approval());
    assert!(policy.is_idempotent());

    let req = SandboxRequest::command(["sh", "-c", "echo safe"])
        .with_env("MODE", "readonly")
        .with_policy(policy);
    let args = sb.build_run_args(&req).expect("valid args");

    assert!(args.contains(&String::from("--network=none")));
    assert!(args.contains(&String::from("--read-only")));
    assert!(args.contains(&String::from("--cap-drop=ALL")));
    assert!(args.contains(&String::from("--security-opt=no-new-privileges:true")));
    assert!(args.contains(&String::from("--pids-limit=32")));
    assert!(args.contains(&String::from("--cpus=0.500")));
    assert!(args.contains(&String::from("/tmp/in:/workspace:ro")));
    assert!(args.contains(&String::from("MODE=readonly")));

    // Reject path traversal in guest mounts.
    let mut bad_policy = SandboxPolicy::strict_read_only();
    bad_policy
        .mounts
        .push(SandboxMount::read_only("/tmp/in", "/workspace/../etc"));
    assert!(bad_policy.validate().is_err());
}

#[tokio::test]
async fn wasm_sandbox_executes_wasi_stdout_and_enforces_fuel_and_memory_limits() {
    let sandbox = WasmSandbox::new().expect("wasmtime init");

    // 1. Real WASI Preview 1 WAT module writing "hello from wasi\n" to stdout (fd 1).
    let hello_wat = br#"
(module
  (import "wasi_snapshot_preview1" "fd_write"
    (func $fd_write (param i32 i32 i32 i32) (result i32)))
  (memory (export "memory") 1)
  (data (i32.const 8) "hello from wasi\n")
  (func (export "_start")
    (i32.store (i32.const 0) (i32.const 8))
    (i32.store (i32.const 4) (i32.const 16))
    (drop (call $fd_write (i32.const 1) (i32.const 0) (i32.const 1) (i32.const 32)))
  )
)
"#;
    let res = sandbox
        .execute(SandboxRequest::wasm(hello_wat.to_vec()))
        .await
        .expect("wasi execution");
    assert_eq!(res.exit_code, 0);
    assert_eq!(res.stdout_text(), "hello from wasi\n");
    assert!(!res.timed_out);
    assert!(res.fuel_consumed.unwrap_or(0) > 0);

    // 2. Infinite loop WAT module must terminate deterministically via fuel exhaustion.
    let infinite_wat = br#"
(module
  (memory (export "memory") 1)
  (func (export "_start")
    (loop $l
      br $l
    )
  )
)
"#;
    let mut fuel_policy = SandboxPolicy::strict_read_only();
    fuel_policy.max_fuel = 10_000;
    let fuel_err = sandbox
        .execute(SandboxRequest::wasm(infinite_wat.to_vec()).with_policy(fuel_policy))
        .await
        .expect_err("infinite loop must exhaust fuel");
    assert!(
        matches!(fuel_err, SandboxError::ResourceLimit(_)),
        "expected ResourceLimit, got {fuel_err:?}"
    );

    // 3. Oversized linear memory module (requests 100 pages = 6.4 MiB) rejected under 1 MiB cap.
    let big_mem_wat = br#"
(module
  (memory (export "memory") 100)
  (func (export "_start"))
)
"#;
    let mut mem_policy = SandboxPolicy::strict_read_only();
    mem_policy.max_memory_bytes = 1024 * 1024;
    let mem_err = sandbox
        .execute(SandboxRequest::wasm(big_mem_wat.to_vec()).with_policy(mem_policy))
        .await
        .expect_err("memory cap must reject 100-page module");
    assert!(
        matches!(mem_err, SandboxError::ResourceLimit(_)),
        "expected ResourceLimit, got {mem_err:?}"
    );
}

#[tokio::test]
async fn sandbox_agent_tool_is_fail_closed_hitl_for_network_or_rw_mounts() {
    let sandbox = Arc::new(WasmSandbox::new().expect("wasmtime init"));

    // Read-only policy -> auto-approved & idempotent.
    let readonly_tool = SandboxAgentTool::new(
        "run_ro",
        "Pure offline compute",
        Arc::clone(&sandbox),
        SandboxPolicy::strict_read_only(),
    );
    let readonly_schema = readonly_tool.schema();
    assert!(readonly_schema.idempotent);
    assert_eq!(readonly_schema.approval, ToolApprovalPolicy::AutoApprove);

    // Policy with RW mount or network -> non-idempotent + RequireApproval + fail-closed execute().
    let mut rw_policy = SandboxPolicy::strict_read_only();
    rw_policy.network = NetworkPolicy::Enabled;
    rw_policy.mounts.push(SandboxMount {
        host_path: "/tmp/out".into(),
        guest_path: String::from("/out"),
        mode: MountMode::ReadWrite,
    });
    rw_policy.timeout = Duration::from_secs(5);
    assert!(rw_policy.requires_hitl_approval());
    assert!(!rw_policy.is_idempotent());

    let writable_tool = SandboxAgentTool::new("run_rw", "Mutating command", sandbox, rw_policy);
    let writable_schema = writable_tool.schema();
    assert!(!writable_schema.idempotent);
    assert!(matches!(
        writable_schema.approval,
        ToolApprovalPolicy::RequireApproval { .. }
    ));

    let peer = ChannelPeer::web("room", "alice");
    let ctx = ToolContext {
        run_id: String::from("run-1"),
        step_id: String::from("tool:0:0:run_rw"),
        actor_key: OmniKey::per_channel(&peer),
        peer,
        traceparent: None,
        approval_audit: None,
    };
    let err = writable_tool
        .execute(&ctx, json!({ "command": ["echo", "nope"] }))
        .await
        .expect_err("direct execute without Grant<ToolApproved> must fail closed");
    assert!(err.message.contains("Grant<ToolApproved>"), "{err:?}");
}
