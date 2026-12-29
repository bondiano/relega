//! Browser WebAssembly bridge and deterministic multi-node Relega simulator
//! driving the real `relega-observer` MVU TUI inside static web pages.
//!
//! All simulation, scenario seeding, and invariant evaluation live in pure
//! safe Rust (`world`, `scenarios`, `evaluator`) so every incident case can be
//! verified natively via `cargo test -p relega-observer-wasm` without a browser.

pub mod evaluator;
pub mod scenarios;
#[cfg(target_arch = "wasm32")]
pub mod wasm;
pub mod world;
