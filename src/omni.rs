//! Omni-Channel shared actor layer re-exported under `relega::omni`.
//!
//! Enabled via `feature = "omni"` — write one stateful actor, command enum (`OmniCommands`),
//! and interactive screen/form (`OmniScreen`, `OmniForm`, `omni_dialog!`) and run it
//! simultaneously across Telegram, Discord, and Web with cross-channel `/link <code>` handoff.

pub use relega_omni::*;
