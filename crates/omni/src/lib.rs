//! Omni-Channel shared actor layer unifying Telegram, Discord, and Web over Relega's
//! persistent storage and actor model.
//!
//! Write one stateful actor, command enum (`#[derive(OmniCommands)]`), and portable screen/form
//! (`OmniScreen`, `OmniForm`, `omni_dialog!`), tune channel-specific presentation with
//! [`ChannelOptions`], and let users seamlessly share one session across Telegram, Discord,
//! and Web via cryptographic one-time `/link <code>` account linking.

pub mod channel;
pub mod event;
pub mod runtime;
pub mod ui;

pub use channel::{
    ChannelPeer, ChannelUserId, IdentityLinker, LinkError, LinkToken, OmniChannel, OmniKey,
    SessionSharePolicy,
};
pub use event::{OmniArgSpec, OmniCommand, OmniCommandError, OmniCommandSpec, OmniEvent};
pub use relega_macros::{OmniCommands, omni_dialog};
pub use runtime::{OmniActor, OmniCtx, OmniError, OmniReply, OmniRuntime, OmniTurnResult};
pub use ui::{
    ChannelOptions, DiscordOptions, OmniButton, OmniButtonStyle, OmniForm, OmniFormField,
    OmniRichText, OmniScreen, OmniTextSpan, TelegramOptions, WebOptions,
};
