# xtask

[Project root](../README.md) · [Development (DX)](https://bondiano.github.io/relega/docs/dx/) · [Architecture](https://bondiano.github.io/relega/docs/architecture/) · [just recipes](../justfile)

Workspace automation, guardrails, and codegen utility. Invoked from the repository root as `cargo relega <command>` or `cargo xtask <command>` (configured in [`.cargo/config.toml`](../.cargo/config.toml)).

See [the command reference](https://bondiano.github.io/relega/docs/dx/#cargo-relega-command-reference) for arguments and [behavior checks](https://bondiano.github.io/relega/docs/dx/#behavior) for the smallest relevant test. `cargo relega --help` and `cargo relega test --help` list the implemented subcommands and suites.

## Boundaries and dependencies

- The harness has no workspace dependencies. [`src/graph.rs`](src/graph.rs) checks internal dependency edges and resolves each consumer separately, including the portable room, core, and runtime without Telegram.
- The graph permits binaries only in `xtask`, [`relega-webchat`](../examples/webchat/README.md), [`relega-webrooms`](../examples/webrooms/README.md), [`relega-discord-example`](../examples/discord/README.md), [`relega-group`](../examples/group/README.md), [`relega-restaurant`](../examples/restaurant/README.md), [`relega-store`](../examples/store/README.md), and [`relega-webhook-example`](../examples/webhook/README.md) (`relega-webhook`).
- Before spawning child `cargo` commands, `CARGO_PKG_NAME` is removed from the environment so third-party subcommands (`cargo-machete`, `cargo-deny`) parse arguments cleanly.

## Modules

| File | Responsibility |
| --- | --- |
| [`src/main.rs`](src/main.rs) | `cargo relega` CLI and orchestration for `lint`, `test`, `doc`, `tla`, `bench`, `api-diff`, `api-watch`, and `check` |
| [`src/backends.rs`](src/backends.rs) | Docker-orchestrated `cargo relega test backends` runner for PostgreSQL 17, Redis 7.4, and Valkey 8 with ephemeral ports, protocol readiness probes, and container cleanup |
| [`src/bench.rs`](src/bench.rs) | Release-mode `cargo relega bench` runner executing the cluster actor load, 100k-key scale, isolation, and live auto-migration suite |
| [`src/tla.rs`](src/tla.rs) | Formal `cargo relega tla` runner invoking TLC across all `specs/tla/*.cfg` specifications |
| [`src/graph.rs`](src/graph.rs) | Layered dependency checks (including aliases and `dev`/`build`) and binary-target enforcement |
| [`src/codegen.rs`](src/codegen.rs) | Bot API 10.5 generator with [request types](src/codegen/requests.rs), [update parsing](src/codegen/updates.rs), and `--check` mode |
| [`src/api_check.rs`](src/api_check.rs) | Checks version agreement across the schema, metadata, generated tables, client, and README, and verifies the schema digest against `codegen/telegram/source.json` |
| [`src/api_diff.rs`](src/api_diff.rs) | Offline semantic diff between two local Bot API schema snapshots (`cargo relega api-diff`) |
| [`src/api_watch.rs`](src/api_watch.rs) | Scheduled upstream check separating Telegram changelog updates from spec-provider lag and download failures (`cargo relega api-watch`) |
| [`src/style.rs`](src/style.rs) | Checks `no-iife`, two-arm wildcard `match` (`--fix`), `totality` in `crates/telegram-types/src/`, crate manifest hygiene, and CI workflow invariants |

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
| `test agents` | Core without default features, the registry's `events` test without defaults, room and cluster tests, CBOR wire/device fixtures, `relega-device`, `relega-webchat`, `relega-webrooms` (plain and `--features durable`), `relega-discord-example` (plain and `--features durable`), then facade tests `dsl` and `scenes` |
| `test cluster` | [Replica simulator](../crates/cluster/README.md), live TCP+mTLS [`relega-cluster-net`](../crates/cluster-net/README.md), [`relega-cluster-telegram`](../crates/cluster-telegram/README.md), and [chat migration](../tests/distributed_chats/main.rs) with default facade features disabled. The [room replication test](../examples/room/tests/replication.rs) belongs to `test agents` |
| `test backends` | Live Docker verification of [`relega-postgres`](../crates/postgres/README.md) (PostgreSQL 17, including durable turn and compaction child-process crash matrices) and [`relega-redis`](../crates/redis/README.md) (Redis 7.4 and Valkey 8 separately) with zero skips |
| `tla` | Exhaustive TLC model checking across `RelegaConsensus.tla`, `RelegaOwnershipHandoff.tla`, and `RelegaReconfigCompaction.tla` (`3->3`/`3->5`/`5->3`) |
| `bench` | Release-mode cluster actor load, 100k-key scale, isolation, and auto-migration benchmarks (`crates/cluster-net/tests/cluster_bench.rs`) |
| `check` | Run `lint`, `cargo test --workspace --locked`, opt-in feature suites (`cbor-fixtures`, `relega-flow` default/`dialog`, `relega-testing/dialog`, `relega-i18n` default/`telegram`, `relega/regex`, `durable`), and `doc` (denying Rustdoc warnings). `test backends`, `tla`, `bench`, [board builds](https://bondiano.github.io/relega/docs/esp32/#builds), and Markdown links run separately |

`api-watch` uses upstream network access and runs independently of `check`.
