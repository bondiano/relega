//! Local mock Telegram Bot API server, open-loop webhook load driver, internal
//! Relega microbenchmarks (`I1..I9`), and end-to-end Telegram bot scenarios (`S1..S6`).

pub mod fixtures;
pub mod internal;
pub mod mock_api;
pub mod scenarios;
pub mod stats;
