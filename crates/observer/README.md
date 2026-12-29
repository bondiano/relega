# relega-observer

[![MSRV](https://img.shields.io/badge/MSRV-1.94-blue)](https://github.com/bondiano/relega/blob/main/Cargo.toml)
[![License](https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-blue)](https://github.com/bondiano/relega/blob/main/LICENSE-MIT)
[![TUI](https://img.shields.io/badge/TUI-ratatui%20%2B%20tachyonfx-26A5E4)](https://github.com/bondiano/relega/blob/main/crates/observer/Cargo.toml)
[![Unsafe](https://img.shields.io/badge/unsafe-forbidden-brightgreen)](https://github.com/bondiano/relega/blob/main/Cargo.toml)

Interactive `ratatui` terminal observer (inspired by Erlang/BEAM Observer and `tokio-console`) for live Relega actor runtimes, durable outbox hosts, and distributed clusters served by [`relega-inspect`](https://github.com/bondiano/relega/blob/main/crates/inspect/README.md).

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/assets/crates/observer.png" alt="relega-observer — cosmic electrical relay wired into a floating holographic terminal monitor displaying neon sparklines and bar gauges" width="220" />
  <br />
  <sub><em><code>relega-observer</code> — live <code>ratatui</code> terminal observer for Relega actors, durable outboxes, and replicated clusters.</em></sub>
</p>

<p align="center">
  <a href="#why-relega-observer">Why</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#architecture">Architecture</a> ·
  <a href="#screens-modals--cli-options">Screens, modals &amp; CLI</a> ·
  <a href="#features--boundaries">Features &amp; boundaries</a> ·
  <a href="#verification">Verification</a> ·
  <a href="https://github.com/bondiano/relega/blob/main/README.md">Workspace</a>
</p>

## Why relega-observer?

Diagnosing a live actor fleet through raw `curl` calls and scrolling log files forces operators to mentally correlate route latency, mailbox backpressure, quarantined keys, durable `Unknown` effects, and cluster shard ownership across terminals.

`relega-observer` brings every live Relega control plane into one responsive keyboard- and mouse-driven terminal UI:

- **Instant zero-setup `--demo` sandbox.** `cargo relega inspect --demo` spawns an in-process multi-stage `OrderState` actor fleet, a quarantined actor, a seeded `MemoryDurableHost` (with unknown effect, exhausted inbox, subscription lag, and schedule), and a live `InspectHost` so you can explore every screen immediately.
- **Multi-node TCP & Unix domain socket fleet view.** Monitor multiple `relega-inspect` nodes concurrently (loopback TCP or UDS), switch active nodes seamlessly, and inspect background health pings without leaving the terminal.
- **Pure Elm MVU architecture + 60 fps `tachyonfx` polish.** All state transitions flow through `update(&mut Model, Msg) -> Vec<Command>`, keeping the TUI headlessly testable via `ratatui::backend::TestBackend` while supporting `NO_COLOR`, `--no-motion`, mouse hit-testing, OSC 52 clipboard copy, and `$VISUAL`/`$EDITOR` external JSON state editing.
- **Safe operational workflows built in.** Inspect live SSE turn taps, copy runnable Rust reproducer tests, reconcile `Unknown` durable effects, or edit actor state with optimistic revision checks — all respecting the server's `allow_mutations` policy.

Launch `relega-observer` from the workspace via `cargo relega inspect` or install/run the `relega-observer` binary against any service embedding [`relega-inspect`](https://github.com/bondiano/relega/blob/main/crates/inspect/README.md).

## It provides

- **7 live operational screens** ([`src/view/`](https://github.com/bondiano/relega/blob/main/crates/observer/src/view/mod.rs)) — `Hub` (multi-node fleet), `Overview`, `Actors` (sorting, presets, live detail, flight recorder), `Routes` (route table, shadow warnings, heatmap), `Durable` (`Unknown` effects, exhausted inbox, subscriptions, schedules), `Cluster` (peers, shard voters, owners), and `Tap` (live SSE stream)
- **9 interactive modals** ([`src/model.rs`](https://github.com/bondiano/relega/blob/main/crates/observer/src/model.rs)) — `Help`, `CommandPalette` (fuzzy search), `Search`, `AddNode`, `StateEditor` (with external `$VISUAL`/`$EDITOR` temp-file round-trip), `InjectEvent`, `Reconcile`, `Reproducer` (Rust syntax highlight + OSC 52 copy), and `Confirm`
- **Dual TCP / UDS HTTP + SSE client** ([`src/client.rs`](https://github.com/bondiano/relega/blob/main/crates/observer/src/client.rs)) — `InspectClient` over `hyper` + `TokioIo<TcpStream | UnixStream>` with 5 s request timeouts and `spawn_sse` frame parsing
- **In-process demo sandbox** ([`src/demo.rs`](https://github.com/bondiano/relega/blob/main/crates/observer/src/demo.rs)) — `DemoSandbox` seeding live actors, durable faults, and background traffic on `127.0.0.1:0`

## Quick start

Launch an instant self-contained live demo right inside your terminal:

```sh
cargo relega inspect --demo
```

Or connect to one or more live [`relega-inspect`](https://github.com/bondiano/relega/blob/main/crates/inspect/README.md) endpoints over TCP loopback or Unix domain sockets:

```sh
cargo relega inspect \
  --url http://127.0.0.1:9091 \
  --url http://127.0.0.1:9092 \
  --token "$RELEGA_INSPECT_TOKEN"

cargo relega inspect --uds /tmp/relega-inspect.sock
```

You can also run the crate binary directly: `cargo run --locked -p relega-observer -- --demo`.

## Architecture

`relega-observer` runs a Tokio Elm-style Model-View-Update (MVU) loop separating pure state transitions (`update`) from async `hyper` HTTP/UDS/SSE commands (`runner`) and declarative `ratatui` + `tachyonfx` rendering (`view` + `motion`).

<p align="center">
  <img src="https://raw.githubusercontent.com/bondiano/relega/main/docs/diagrams/d2/28-observer-tui-pipeline.svg" alt="relega-observer Elm MVU pipeline from relega-inspect nodes and crossterm input through InspectClient, Tokio runner, update(Model, Msg), and ratatui/tachyonfx" width="520" />
  <br />
  <sub><em>Elm MVU loop connecting <code>relega-inspect</code> HTTP/SSE streams and terminal events to <code>ratatui</code> (<a href="https://github.com/bondiano/relega/blob/main/docs/diagrams/d2/28-observer-tui-pipeline.d2">D2 source</a>).</em></sub>
</p>

```text
relega-inspect nodes (TCP / UDS / --demo)          Terminal (crossterm key/mouse/resize)
          │                                                       │
    InspectClient (Hyper + SSE)                           input::message(&ev, &mouse)
          └──────────────────> Tokio MVU Loop (runner.rs) <───────┘
                                       │
                         update(&mut Model, Msg) -> Vec<Command>
                                       │
                         view::draw (7 screens, 9 modals) + tachyonfx Motion
                                       │
                         Terminal frame (60fps anim / 32ms idle, OSC 52, $EDITOR)
```

## Screens, modals & CLI options

| CLI flag | Default | Description |
| --- | --- | --- |
| `--url <URL>` | `http://127.0.0.1:9091` | Repeatable `relega-inspect` HTTP base URL (used if no `--url`/`--uds` given) |
| `--uds <PATH>` | *(none)* | Repeatable Unix domain socket path (`#[cfg(unix)]`) |
| `--token <TOKEN>` | `$RELEGA_INSPECT_TOKEN` | Optional Bearer token sent to every configured node |
| `--refresh-ms <MS>` | `500` | Active-node poll interval in milliseconds (clamped `>= 100`) |
| `--demo` | `false` | Start an embedded live `DemoSandbox` (`allow_mutations = true`) |
| `--screen <NAME>` | `hub` | Initial screen: `hub`, `overview`, `actors`, `routes`, `durable`, `cluster`, or `tap` |
| `--no-color` | auto (`NO_COLOR`) | Disable ANSI color styling (also honors `NO_COLOR` env var) |
| `--no-motion` | `false` | Disable `tachyonfx` transition animations |

- **Navigation:** `Backspace` pops the navigation history stack (`Place`), command palette provides fuzzy screen/action jump, mouse click/scroll hit-maps (`MouseMap`) work alongside full keyboard control, and pressing external-edit suspends raw mode/alt-screen cleanly to open actor JSON in `$VISUAL` / `$EDITOR` / `vi`.

## Features & boundaries

- **Features:** none (ships both library modules and the `relega-observer` binary target).
- **Dependencies (`cargo relega graph`, `Build::Observer`):** depends on `relega-inspect`, `relega-core`, `relega-tokio`, `relega-storage`, `relega-cluster-net`, `ratatui`, `tachyonfx`, `hyper`, `hyper-util`, `clap`, `tokio`, `serde`, `serde_json`, `tempfile`, and `thiserror` — zero Telegram, `reqwest`/`ureq`, or SQLite dependencies.

## Verification

```sh
cargo test --locked -p relega-observer
```

Key suite: [headless `TestBackend` MVU roundtrip across all 7 screens, modals, `tachyonfx`, `NO_COLOR`, and mouse flow against `DemoSandbox`](https://github.com/bondiano/relega/blob/main/crates/observer/tests/observer_tui.rs).

## Related crates & docs

- [Operations Guide](https://github.com/bondiano/relega/blob/main/docs/operations.md) · [Development (DX)](https://github.com/bondiano/relega/blob/main/docs/dx.md)
- Companion server & instrumented crates: [`relega-inspect`](https://github.com/bondiano/relega/blob/main/crates/inspect/README.md) · [`relega-tokio`](https://github.com/bondiano/relega/blob/main/crates/tokio/README.md) · [`relega-storage`](https://github.com/bondiano/relega/blob/main/crates/storage/README.md) · [`relega-cluster-net`](https://github.com/bondiano/relega/blob/main/crates/cluster-net/README.md)

## License

Dual-licensed under [MIT](https://github.com/bondiano/relega/blob/main/LICENSE-MIT) or [Apache-2.0](https://github.com/bondiano/relega/blob/main/LICENSE-APACHE), at your option.
