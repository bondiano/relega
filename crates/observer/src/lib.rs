//! Interactive `ratatui` BEAM-Observer-style MVU TUI for live Relega actor
//! runtimes, durable hosts, and distributed clusters served by `relega-inspect`.
//!
//! Structured in the Elm architecture: [`input::message`] turns terminal and
//! mouse events into [`msg::Msg`], [`update::update`] is the sole mutator of
//! [`model::Model`] and returns async [`msg::Command`]s, [`view::draw`] renders
//! the frame and captures hit regions, and [`motion::Motion`] plays short
//! `tachyonfx` transitions over the drawn frame.

pub mod client;
pub mod demo;
pub mod input;
pub mod kit;
pub mod model;
pub mod motion;
pub mod mouse;
pub mod msg;
pub mod runner;
pub mod update;
pub mod view;
