//! Curated, clash-free prelude for shared Omni-Channel bots (Telegram, Discord, and Web).
//!
//! Import with `use relega_omni::prelude::*;` (or `use relega::omni::prelude::*;`)
//! to bring the shared actor, session, screen/form/dialog DSLs, channel options,
//! account linking, and enabled live channel runners into scope.

pub use relega_macros::{OmniCommands, OmniForm, omni_dialog};

pub use crate::bot::{OmniBot, OmniSession};
pub use crate::channel::{
    ChannelPeer, ChannelUserId, IdentityLinker, LinkError, LinkToken, OmniChannel, OmniKey,
    SessionSharePolicy,
};
pub use crate::dialog::{
    DialogActionOutcome, DialogFormOutcome, DialogSessionState, OmniButtonRow, OmniDialog,
    OmniDialogAction, OmniDialogStep, OmniNav, OmniView,
};
pub use crate::event::{
    OmniArgSpec, OmniCommand, OmniCommandError, OmniCommandSpec, OmniEvent, link_command_spec,
};
pub use crate::form::{FormOrigin, FormValidationError, OmniFormSpec, PendingFormState};
pub use crate::i18n::OmniI18n;
#[cfg(feature = "discord-runner")]
pub use crate::runners::discord::{
    DiscordRunnerConfig, DiscordRunnerError, run_discord_gateway, sync_discord_commands,
};
#[cfg(feature = "telegram-runner")]
pub use crate::runners::telegram::{
    TelegramRunnerConfig, TelegramRunnerError, run_telegram_polling, sync_telegram_commands,
};
#[cfg(feature = "web-axum")]
pub use crate::runners::web::{OmniWebConfig, omni_web_router};
pub use crate::runtime::{
    OmniActor, OmniCtx, OmniError, OmniReply, OmniRuntime, OmniTurnResult, OmniTurnUpdate,
};
pub use crate::ui::{
    ChannelOptions, DiscordOptions, OmniButton, OmniButtonStyle, OmniForm, OmniFormField,
    OmniFormFieldKind, OmniRichText, OmniScreen, OmniSelectOption, OmniTextSpan, TelegramOptions,
    WebOptions,
};
