---
title: "Testing Guide"
description: "Relega verifies behavior across layered test tiers — from fast in-memory conversation tests with zero HTTP or Tokio overhead to OS child-process crash matrices, real…"
sidebar:
  label: "Testing"
---

Relega verifies behavior across layered test tiers — from fast in-memory conversation tests with zero HTTP or Tokio overhead to OS child-process crash matrices, real PostgreSQL/Redis/Valkey suites, deterministic chaos simulations, and TLA+ model checking.

## 1. Testing tiers

![Layered testing pyramid from pure aggregates and offline DSL up to Docker backends and TLC formal verification](/relega/diagrams/d2/15-testing-tiers.svg)

| Tier | Entry point | What it proves | Speed / requirements |
| --- | --- | --- | --- |
| **Pure unit & aggregate tests** | `cargo relega test core`, `cargo test -p relega-room --test portable` | Pure `Aggregate::decide`/`evolve`, CBOR wire bounds, routing, formatting, and retry/conflict rules without network or Tokio | Milliseconds, offline |
| **Conversation DSL (`relega-testing`)** | `cargo relega test testing` | End-to-end `Program` execution with `send`, `click("label")`, `capture_button`, `expect_reply`, `expect_state`, and recorded Bot API payloads — HTTP- and Tokio-free | Milliseconds, offline |
| **Dialog driver & `insta` snapshots** | `cargo test -p relega-testing --features dialog`, `cargo test -p relega-restaurant` | Live-message `DialogDriver` transcripts, rendered HTML/Markdown frames, keyboard grids, base36 `@<rev>` callback fencing, and DOT/Mermaid dialog graphs | Fast, offline |
| **Concurrent key-owner rig & runtime** | `cargo test -p relega-testing --features tokio`, `cargo relega test runtime`, `cargo relega test http` | Per-key FIFO queues, backpressure, supervision quarantine, virtual-clock timers, outbound queue/broadcast priority, and loopback HTTP polling/webhooks | Seconds, loopback only |
| **OS child-process crash suites** | `cargo test -p relega-sqlite`, `cargo test -p relega-group`, `cargo test -p relega-restaurant`, `cargo test -p relega-webrooms --features durable` | Real `abort()` crashes at `Tx1`/`Tx2`, outbox dispatch, schedule firing, and event-sourcing compaction boundaries over SQLite WAL (`synchronous=FULL`) | Seconds, local temp files |
| **Real external backends** | `cargo relega test backends` | PostgreSQL 17 (KV + durable host + crash matrix + flows), Redis 7.4, and separate Valkey 8 containers with zero skipped tests | Requires Docker or `RELEGA_*_URL` |
| **Distributed verification & TLA+** | `cargo relega test cluster`, `cargo relega tla`, `cargo relega bench` | 256-seed DST chaos, exhaustive BFS, live 3/5-voter TCP+mTLS clusters, Wing–Gong linearizability, TLC (>105M states), and release-mode load benchmarks | Seconds to minutes |
| **Standalone external consumers** | `cargo relega test consumer` | Copies 5 independent crates (`echo`, `client`, `minimal-bot`, `adapters-bot`, `mixed-consumer`) outside the workspace to verify compilation and dependency isolation | Seconds, offline |
| **Compile-fail diagnostics** | `cargo test --test compile_fail` | Verifies type-safety boundaries at registration sites (mismatched sessions, `!Sync` `Grant<T>` in sessions, unverified `InitData` where `VerifiedInitData` is required) | Seconds, offline |

## 2. Offline conversation DSL (`relega-testing`)

[`conversation()`](https://github.com/bondiano/relega/blob/main/crates/testing/README.md) runs the exact same `Program` and `session_key` function as production `Registry`, recording outgoing Bot API JSON locally:

```rust
use relega::telegram::prelude::*;
use relega_testing::{conversation, mock::MockClient};

async fn echo(Text(body): Text, ctx: Ctx<MockClient>) -> BotResult<String> {
    ctx.answer(body.clone()).await?;
    Ok(Change::Set(body))
}

fn main() {
    conversation()
        .as_user(1)
        .send("Summer")
        .expect_reply("Summer")
        .expect_state(|state: &String| state == "Summer")
        .run(
            |api| Bot::new(api).plugin(Router::new().on(text, echo)),
            String::new,
        );
}
```

Key capabilities:
- **Context controls:** `as_user(id)`, `in_chat(id, kind)`, and `at(unix_seconds)` configure subsequent turns. (`at` sets message dates without touching runtime timers.)
- **Inline buttons.** `click("Yes")` looks up a visible label on the last keyboard. Create `let slot = relega_testing::ButtonSlot::new();`, save the button with `.capture_button("Yes", &slot)`, then call `.click_captured(&slot)` after editing the message or changing permissions.
- **Failure-path honesty:** the mock records outbound attempts *before* choosing a response. Always assert both the returned outcome/error and the resulting session state separately; for crash recovery and external side effects, inspect the durable store and receiver directly.

## 3. Dialog testing and snapshot verification

With `relega-testing --features dialog`, [`DialogDriver`](https://github.com/bondiano/relega/blob/main/crates/testing/src/dialog_driver.rs) drives live-message dialogs offline through the full `Update -> FlowRegistryPlugin -> DialogEngine` pipeline:

- Inspect persisted `instance_id`, typed dialog `State`, step history, and active locale (`set_locale`).
- Interact by visible label (`press_label`, `press_label_nth`), explicit action (`press_action`), captured handles (`capture_button` + `replay_button`), raw callback payloads, user text, or photos.
- Snapshot full Bot API transcripts (`transcript()`), rendered window frames (`window_frame`), keyboard grids (`keyboard_grid`), and exported DOT/Mermaid dialog graphs (`to_dot`, `to_mermaid`) with `insta`.

See [`crates/testing/tests/dialog_snapshots.rs`](https://github.com/bondiano/relega/blob/main/crates/testing/tests/dialog_snapshots.rs) and [`examples/restaurant/tests/restaurant_booking.rs`](https://github.com/bondiano/relega/blob/main/examples/restaurant/tests/restaurant_booking.rs) for complete examples.

## 4. Testing crash recovery and distributed faults

- **Simulated crashes:** `relega-storage` fault wrappers and `SqliteDurableHost` / `PostgresDurableHost` crash hooks allow aborting a spawned child test binary at exact transaction and compaction points, then restarting in a second child process to verify WAL/database recovery without duplicating side effects.
- **Cluster simulation vs. live nodes:** use `relega-cluster::sim::Network` for deterministic packet drops, reorders, partitions, and virtual disk failures; use `relega-cluster-net` tests to validate real TCP+mTLS sockets, `fsync` disks, Joint Consensus reconfiguration, and live handoff across OS processes.
- **External live smoke tests:** live network tests (such as `live_discord_smoke` in `examples/discord`) are `#[ignore]`d by default and require explicit opt-in environment variables so `cargo relega check` stays 100% deterministic offline.

## 5. Agent Evals & Time-Travel Replay (`relega-testing --features agent`)

With `relega-testing --features agent`, [`EvalSuite`](https://github.com/bondiano/relega/blob/main/crates/testing/src/eval.rs) runs JSON scenario datasets against any `DurableAgentRunner` (offline with `ScriptedLlm` or against a live provider):

- Assert deterministic trajectory invariants: `expected_tools`, `forbidden_tools`, `expect_hitl`, `expect_guardrail_block`, `expected_substrings`, `forbidden_substrings`, and `max_steps` / `max_tokens` / `max_cost_microdollars`.
- Attach an `EvalJudge` such as `LlmEvalJudge` to grade open-ended rubrics on `[0.0, 1.0]` and export JSON or Markdown CI scorecards (`EvalReport::to_json_pretty`, `EvalReport::to_markdown`).
- Debug regressions with `DurableAgentRunner::fork_from_step` (immutable branch replay from step `0..=N` with prompt or tool-output overrides). See [`crates/testing/tests/agent_evals_and_timetravel.rs`](https://github.com/bondiano/relega/blob/main/crates/testing/tests/agent_evals_and_timetravel.rs).
