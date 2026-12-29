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
    #[step("ask_payment")]
    Payment,
    #[step("confirm")]
    Confirm,
}
```

Duplicate, empty, or NUL-containing wire names fail at compile time.

## Building and running a flow

Define step handlers on [`Flow::builder`](https://github.com/bondiano/relega/blob/main/crates/flow/src/engine.rs) (or `Flow::with_codec` for versioned `SessionCodec` schema migrations). Each step receives the context and `FlowInstance<Data>` and returns a `StepDecision`:

- `StepDecision::wait(inst, WaitKind)` — persist the step and park until a matching input (`WaitKind::Text`, `Callback`, `Photo`, `Any`, etc.) or timeout arrives.
- `StepDecision::goto(inst, NextStep)` — transition immediately to another step.
- `StepDecision::complete(inst, output)` — delete the active instance and run `on_complete`.
- `StepDecision::cancel(inst)` — abort the flow and run `on_cancel`.

```rust
use std::sync::Arc;
use relega_flow::{Flow, FlowEngine, FlowInstance, KvFlowStore, StepDecision, WaitInput, WaitKind};

let flow = Arc::new(
    Flow::builder("checkout", CheckoutStep::Address)
        .ttl_ms(600_000)
        .step(CheckoutStep::Address, |ctx: &AppCtx, mut inst: FlowInstance<CheckoutData>| {
            Box::pin(async move {
                match inst.input().clone() {
                    WaitInput::Pending => {
                        ctx.send("Enter your shipping address:").await?;
                        Ok(StepDecision::wait(inst, WaitKind::Text))
                    }
                    WaitInput::Text(addr) => {
                        inst.data.address = addr;
                        Ok(StepDecision::goto(inst, CheckoutStep::Confirm))
                    }
                    _ => Ok(StepDecision::wait(inst, WaitKind::Text)),
                }
            })
        })
        .step(CheckoutStep::Confirm, confirm_step)
        .build()?,
);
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
