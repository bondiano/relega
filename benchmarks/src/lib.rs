//! Local mock Telegram Bot API server, open-loop webhook load driver, internal
//! Relega microbenchmarks (`I1..I10`), and end-to-end Telegram bot scenarios (`S1..S6`).

pub mod compare_report;
pub mod discord_bench;
pub mod fault_compare;
pub mod fixtures;
pub mod http_bench;
pub mod internal;
pub mod mock_api;
pub mod scenarios;
pub mod stats;
