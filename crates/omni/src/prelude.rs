//! Curated clash-free prelude for Relega Omni-Channel actors (`use relega_omni::prelude::*`
//! or `use relega::omni::prelude::*`).

pub use crate::{
    BgDialogCommand, BgDialogOp, BgDialogResult, BgManager, BgUpdateMode, ChannelCapabilities,
    ChannelId, ChannelOptionExt, ChannelOptions, ChannelPeer, ChannelUserId, DialogActionOutcome,
    DialogFormOutcome, DialogSessionState, DiscordOptions, FileIdCache, FileIdCacheKey,
    FormCapability, FormValidationError, Grant, IdentityLinker, InvalidChannelId, LinkError,
    LinkToken, MediaCacheKey, OmniActor, OmniAttachment, OmniAttachmentKind, OmniBot, OmniButton,
    OmniButtonRow, OmniButtonStyle, OmniChannel, OmniChannelAdapter, OmniCommand, OmniCommandError,
    OmniCommandSpec, OmniCommands, OmniCtx, OmniDialog, OmniDialogAction, OmniDialogStep,
    OmniError, OmniEvent, OmniForm, OmniFormField, OmniFormFieldKind, OmniFormSpec, OmniI18n,
    OmniKey, OmniMediaSource, OmniNav, OmniPushSink, OmniReply, OmniRichText, OmniRuntime,
    OmniScreen, OmniSelectOption, OmniSession, OmniStreamCollector, OmniStreamConfig,
    OmniStreamFrame, OmniStreamSpec, OmniTextSpan, OmniTurnResult, OmniTurnUpdate, OmniView,
    Provides, PushTarget, Res, SessionSharePolicy, StreamingCapability, TelegramOptions, TurnScope,
    WebOptions, adapt_screen_to_capabilities, link_command_spec, omni_dialog,
};

#[cfg(feature = "web-axum")]
pub use crate::runners::web::{OmniWebConfig, omni_web_router};

#[cfg(feature = "telegram-runner")]
pub use crate::runners::telegram::{
    TelegramDeliveryContext, TelegramPushSink, TelegramRunnerConfig, run_telegram_polling,
};

#[cfg(feature = "telegram-webhook")]
pub use crate::runners::telegram::{TelegramWebhookConfig, omni_telegram_webhook_router};

#[cfg(feature = "discord-runner")]
pub use crate::runners::discord::{DiscordPushSink, DiscordRunnerConfig, run_discord_gateway};

#[cfg(feature = "discord-webhook")]
pub use crate::runners::discord::omni_discord_interactions_router;
