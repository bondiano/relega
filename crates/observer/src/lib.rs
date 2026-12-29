//! Interactive `ratatui` BEAM-Observer-style MVU TUI for live Relega actor
//! runtimes, durable hosts, and distributed clusters served by `relega-inspect`.
//!
//! Structured in the Elm architecture: [`input::message`] turns terminal and
//! mouse events into [`msg::Msg`], [`update::update`] is the sole mutator of
//! [`model::Model`] and returns async [`msg::Command`]s, [`view::draw`] renders
//! the frame and captures hit regions, and [`motion::Motion`] plays short
//! `tachyonfx` transitions over the drawn frame.
//!
//! With `--no-default-features`, the pure MVU core, views, and `tachyonfx`
//! transitions compile cleanly to `wasm32-unknown-unknown` with zero OS or
//! Tokio dependencies.

#[cfg(feature = "native")]
pub mod client;
#[cfg(feature = "native")]
pub mod demo;
pub mod event;
pub mod input;
pub mod kit;
pub mod model;
pub mod motion;
pub mod mouse;
pub mod msg;
#[cfg(feature = "native")]
pub mod runner;
pub mod target;
pub mod update;
pub mod view;
