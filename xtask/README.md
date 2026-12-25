# xtask

[Project root](../README.md) · [Development (DX)](../docs/dx.md) · [Architecture](../docs/architecture.md) · [just recipes](../justfile)

Workspace automation, guardrails, and codegen utility. Invoked from the repository root as `cargo relega <command>` or `cargo xtask <command>` (configured in [`.cargo/config.toml`](../.cargo/config.toml)).

See [the command reference](../docs/dx.md#cargo-relega-command-reference) for arguments and [behavior checks](../docs/dx.md#behavior) for the smallest relevant test. `cargo relega --help` and `cargo relega test --help` list the implemented subcommands and suites.

## Boundaries and dependencies

- The harness has no workspace dependencies. [`src/graph.rs`](src/graph.rs) checks internal dependency edges and resolves each consumer separately, including the portable room, core and runtime without Telegram.
- The graph permits the `xtask` binary and the [WebSocket example](../examples/webchat/README.md).
- Before spawning child `cargo` commands, `CARGO_PKG_NAME` is removed from the environment so third-party subcommands (`cargo-machete`, `cargo-deny`) parse arguments cleanly.

## Modules

| File | Responsibility |
| --- | --- |
| [`src/main.rs`](src/main.rs) | `cargo relega` CLI and orchestration for `lint`, `test`, `doc`, `api-diff`, `api-watch`, and `check` |
| [`src/graph.rs`](src/graph.rs) | Layered dependency checks (including aliases and `dev`/`build`) and binary-target enforcement |
| [`src/codegen.rs`](src/codegen.rs) | Bot API 10.5 generator with [request types](src/codegen/requests.rs), [update parsing](src/codegen/updates.rs), and `--check` mode |
| [`src/api_check.rs`](src/api_check.rs) | Checks version agreement across the schema, metadata, generated tables, client and README, and verifies the schema digest against `codegen/source.json` |
| [`src/api_diff.rs`](src/api_diff.rs) | Offline semantic diff between two local Bot API schema snapshots (`cargo relega api-diff`) |
| [`src/api_watch.rs`](src/api_watch.rs) | Scheduled upstream check separating Telegram changelog updates from spec-provider lag and download failures (`cargo relega api-watch`) |
| [`src/style.rs`](src/style.rs) | Checks `no-iife`, `totality` in `crates/types/src/` and CI workflow invariants |

## Verification

Run the checks for changes to the harness and actor boundaries from the workspace root.

```sh
cargo relega test xtask
cargo relega test agents
cargo relega test cluster
cargo relega check
```

| Command | Actual coverage |
| --- | --- |
| `test agents` | Core without default features, the registry's `events` test without defaults, room and cluster tests, web chat, then facade tests `dsl` and `scenes` |
| `test cluster` | [Replica simulator](../crates/cluster/README.md) and [chat migration](../tests/distributed_chats/main.rs) with default facade features disabled. The [room replication test](../examples/room/tests/replication.rs) belongs to `test agents` |
| `check` | Run `lint`, `cargo test --workspace --locked` and `doc`. The latter denies Rustdoc warnings. Independent feature suites, [board builds](../docs/roadmap/esp32.md#h0) and Markdown links need separate checks |

The [messaging roadmap](../docs/roadmap/messaging.md) names future acceptance tests. The harness has no persistent-host or live cluster suite yet. `api-watch` uses upstream network access and runs independently of `check`.
