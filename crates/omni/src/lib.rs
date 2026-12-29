//! Omni-Channel shared actor layer unifying Telegram, Discord, and Web over Relega's
//! persistent storage and actor model.
//!
//! Write one stateful bot (`OmniBot`), command enum (`#[derive(OmniCommands)]`), typed form
//! (`#[derive(OmniForm)]`), and interactive state-machine dialog (`omni_dialog!`), tune
//! channel-specific presentation with [`ChannelOptions`], localize with [`OmniI18n`]
//! (`feature = "i18n"`), and run simultaneously across Telegram, Discord, and Web with
//! cryptographic one-time `/link <code>` account linking and live WebSocket synchronization.

pub mod bot;
pub mod channel;
pub mod dialog;
pub mod event;
pub mod form;
pub mod i18n;
pub mod prelude;
#[cfg(any(
    feature = "telegram-runner",
    feature = "discord-runner",
    feature = "web-axum"
))]
pub mod runners;
pub mod runtime;
mod sync;
pub mod ui;

pub use bot::{OmniBot, OmniSession};
pub use channel::{
    ChannelPeer, ChannelUserId, IdentityLinker, LinkError, LinkToken, OmniChannel, OmniKey,
    SessionSharePolicy,
};
pub use dialog::{
    DialogActionOutcome, DialogFormOutcome, DialogSessionState, OmniButtonRow, OmniDialog,
    OmniDialogAction, OmniDialogStep, OmniNav, OmniView,
};
pub use event::{
    OmniArgSpec, OmniCommand, OmniCommandError, OmniCommandSpec, OmniEvent, link_command_spec,
};
pub use form::{FormOrigin, FormValidationError, OmniFormSpec, PendingFormState};
pub use i18n::OmniI18n;
pub use relega_macros::{OmniCommands, OmniForm, omni_dialog};
pub use runtime::{
    OmniActor, OmniCtx, OmniError, OmniReply, OmniRuntime, OmniTurnResult, OmniTurnUpdate,
};
pub use ui::{
    ChannelOptions, DiscordOptions, OmniButton, OmniButtonStyle, OmniForm, OmniFormField,
    OmniFormFieldKind, OmniRichText, OmniScreen, OmniSelectOption, OmniTextSpan, TelegramOptions,
    WebOptions,
};
