---
title: "Persistent Flows"
description: "relega-flow provides persistent, versioned, multi-step state machines that survive restarts, release worker tasks completely while parked, and compose across SQLite, PostgreSQL…"
---

[`relega-flow`](https://github.com/bondiano/relega/blob/main/crates/flow/README.md) provides persistent, versioned, multi-step state machines that survive restarts, release worker tasks completely while parked, and compose across SQLite, PostgreSQL 17, Redis 7.4, and Valkey 8. Its default build has **zero Telegram or Tokio dependencies**, while optional `telegram` and `dialog` features connect it directly to Telegram bots.

![Persistent flow lifecycle, versioned KvFlowStore, dual deadlines, and DurableFlowDriver](/relega/diagrams/d2/12-flow-lifecycle.svg)

Every resumed update loads the versioned instance (`envelope_version` + `data_version`), checks dual deadlines (`ttl` and `wait_timeout_at`), runs the current wire-named step, and commits the resulting `StepDecision` — using `DurableFlowDriver` + `OperationLedger` when confirm-vs-timeout races must be serialized atomically.

## When to use Flows vs. Scenes vs. Dialogs

- Use **[Short Waits & Scenes](/relega/docs/scenes/)** when a quick Q&A or simple session enum is enough.
- Use **Persistent Flows** when you own custom multi-message Telegram UX (or non-Telegram workflows) that must survive crashes, support dual timeouts, branch conditionally, or fork/join subflows.
- Use **[Live-Message Dialogs](/relega/docs/dialogs/)** when the UI is one single Telegram message edited in place with managed widgets and Back navigation (dialogs compile directly onto `relega-flow`).

## Refactor-safe step keys (`#[derive(FlowStep)]`)

Every flow step carries an explicit, immutable wire name via `#[step("...")]` so renaming a Rust enum variant never breaks persisted records in production:

```rust
use relega_flow::FlowStep;

#[derive(FlowStep, Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum CheckoutStep {
    #[step("ask_address")]
    Address,
    #[step("confirm")]
    Confirm,
}
```

Duplicate, empty, or NUL-containing wire names fail at compile time.

## Building and running a flow

Define step handlers on [`Flow::builder`](https://github.com/bondiano/relega/blob/main/crates/flow/src/engine.rs) (or `Flow::with_codec` for versioned `SessionCodec` schema migrations). Each step receives the context and `FlowInstance<Data>` and returns a `StepDecision`:

- `StepDecision::wait(inst, WaitKind)` — persist the step and park until a matching input (`WaitKind::Text`, `Callback`, `Photo`, `Any`, etc.) or timeout arrives.
- `StepDecision::next(inst, next_step)` — transition immediately to another step.
- `StepDecision::complete(inst, output)` — delete the active instance and run `on_complete`.
- `StepDecision::cancel(inst)` — abort the flow and run `on_cancel`.

Define the following function in the same module as `CheckoutStep`.

```rust
use relega_flow::{Flow, FlowBuildError, StepDecision, WaitInput, WaitKind};

fn checkout() -> Result<Flow<CheckoutStep, String, (), (), String>, FlowBuildError> {
    Flow::<CheckoutStep, String, (), (), String>::builder("checkout", CheckoutStep::Address)
        .ttl_ms(600_000)
        .step(CheckoutStep::Address, |_, mut inst| {
            Box::pin(async move {
                if let WaitInput::Text(address) = inst.input() {
                    inst.data = address.clone();
                    Ok(StepDecision::next(inst, CheckoutStep::Confirm))
                } else {
                    Ok(StepDecision::wait(inst, WaitKind::Text))
                }
            })
        })
        .step(CheckoutStep::Confirm, |_, inst| {
            Box::pin(async move {
                match inst.input() {
                    WaitInput::Text(reply) if reply == "yes" => {
                        let address = inst.data.clone();
                        Ok(StepDecision::complete(inst, address))
                    }
                    WaitInput::Text(_) => Ok(StepDecision::cancel(inst)),
                    _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                }
            })
        })
        .build()
}
```

## Versioned persistence and dual deadlines

Every stored [`FlowInstance`](https://github.com/bondiano/relega/blob/main/crates/flow/src/instance.rs) carries two independent schema versions:

- `envelope_version` — format of `relega-flow`'s own wrapper metadata.
- `data_version` — your domain `Data` schema version via `relega_storage::SessionCodec`.

Unknown future versions fail closed without partial reads or overwriting stored bytes.

**Dual deadlines** prevent abandoned flows from accumulating forever while keeping active steps responsive:

- **Total flow TTL (`ttl_ms`):** checked strictly as `now - created_at > ttl`; user activity never extends the total TTL.
- **Per-wait timeout:** checked strictly as `now > wait_timeout_at`.
- Records remain readable past logical expiry so `on_timeout` runs cleanly after CAS-fenced deletion.

## Multi-flow registry, composition, subflows & fork/join

[`FlowRegistry`](https://github.com/bondiano/relega/blob/main/crates/flow/src/registry.rs) hosts multiple flows and live-message dialogs inside one bot:

- **Deterministic conflict resolution:** if multiple flows wait on the same input kind for one user, the registry resumes the most recently updated instance (tie-breaking by flow name).
- **Re-entry policies:** declare explicitly what happens when a user triggers a flow that is already running (resume, restart, or reject).
- **Composition (`compose.rs`):** chain flows sequentially, route conditionally, attach global and per-step enter/exit hooks and middleware, spawn restart-safe nested **subflows**, and execute declared-order **fork/join** branches.
- **Telegram integration:** mount `FlowPlugin` or `FlowRegistryPlugin` inside your `Bot` pipeline after global commands such as `/cancel` so escape commands always win over a parked step.

## Crash-safe confirmation (`DurableFlowDriver`)

When a user clicks **Confirm** at the same instant a flow's timeout fires — or when a process crashes between committing a domain booking and clearing the flow record — pair `FlowEngine` with [`DurableFlowDriver`](https://github.com/bondiano/relega/blob/main/crates/flow/src/durable.rs) over `SqliteDurableHost` / `PostgresDurableHost` and `OperationLedger`:

1. Derive a deterministic business operation ID inside the flow state (for example `booking_confirm:<id>`).
2. Commit the domain record idempotently **before** returning `StepDecision::complete`.
3. `DurableFlowDriver` serializes confirm-vs-timeout races atomically through the durable host so neither duplicate commits nor split-brain completions can occur.

See [Storage & Persistence](/relega/docs/storage/) and [`examples/restaurant`](https://github.com/bondiano/relega/blob/main/examples/restaurant/README.md) for real OS `abort()` crash-matrix verification.

## Imperative durable workflows (`durable_flow!` / `#[durable_dialog]`)

When a workflow reads better as linear Rust (`let`, `if`/`else`, `match`, `loop`/`while`) than as a hand-written step table, annotate an `async fn` with `#[durable_dialog]` or `durable_flow!` (`relega_flow::durable_dialog`). Relega compiles the function at macro-expansion time into a versioned, JSON-serializable `DurableMachine` backed by `StepJournal` and `AwakeableRegistry` (`relega_storage::execution`)—with zero suspended futures or closures persisted to storage:

Here `quote` and `charge` return test values. No payment is made. Use `relega-flow`, `relega-storage`, `serde` with the `derive` feature, and `serde_json`.

```rust
use relega_flow::{DurableMachineError, durable_dialog};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
struct OrderReceipt {
    name: String,
    amount: u64,
    tx_id: String,
}

struct CheckoutDeps;

impl CheckoutDeps {
    async fn quote(&self, _name: &str) -> Result<u64, DurableMachineError> {
        Ok(500)
    }

    async fn charge(&self, _name: &str, _amount: u64) -> Result<String, DurableMachineError> {
        Ok("demo-transaction".to_owned())
    }
}

#[durable_dialog(name = "checkout", version = 1)]
async fn checkout_flow(
    ctx: &mut DurableMachineCtx<'_, CheckoutDeps>,
) -> Result<OrderReceipt, DurableMachineError> {
    let name: String = wait_text!("Enter your name:");
    let choice: String = wait_action!("Confirm?", ["pay", "cancel"]);
    if choice != "pay" {
        return Err(DurableMachineError::Machine("cancelled".into()));
    }

    // Memoized across restarts under deterministic step IDs:
    let amount: u64 = step!("quote", idempotent = true, {
        ctx.deps().quote(&name).await
    });
    // Non-idempotent steps flush Pending before I/O and fail closed to Unknown on crash:
    let tx_id: String = step!("charge", idempotent = false, {
        ctx.deps().charge(&name, amount).await
    });

    // Durable external callback with atomic schedule timeout:
    let approved: bool = awakeable!("manager_approval", timeout_ms = 5_000);
    if !approved {
        return Err(DurableMachineError::Machine("rejected".into()));
    }

    sleep!(1_000);
    Ok(OrderReceipt { name, amount, tx_id })
}
```

- **Suspension markers:** `wait_text!`, `wait_action!`, `awakeable!`, `try_awakeable!`, `step!`, and `sleep!`.
- **Fail-closed crash recovery:** non-idempotent `step!(..., idempotent = false, ...)` flushes `StepStatus::Pending` before invoking side effects; if the process crashes mid-flight, recovery blocks in `StepStatus::Unknown` until an operator reconciles it via `StepReconcileAction`.
- **Versioned migrations:** specify `version = N` and an optional `migrate = ...` function to evolve persisted `DurableExecutionEnvelope` state cleanly across deployments. See [`crates/flow/tests/durable_flow_macro.rs`](https://github.com/bondiano/relega/blob/main/crates/flow/tests/durable_flow_macro.rs).
