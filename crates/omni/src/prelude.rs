//! Curated clash-free prelude for Relega Omni-Channel actors (`use relega_omni::prelude::*`
//! or `use relega::omni::prelude::*`).

pub use crate::{
    AccountRecord, AttachmentDeliveryReport, AttachmentPolicy, AttachmentValidation,
    BgDialogCommand, BgDialogOp, BgDialogResult, BgManager, BgUpdateMode, BindingVisibility,
    CaseAttachmentRef, CaseMessage, CaseParticipant, CaseStatus, ChannelCapabilities, ChannelId,
    ChannelMutationSupport, ChannelOptionExt, ChannelOptions, ChannelPeer, ChannelUserId,
    ChatBinding, ConversationCase, ConversationDirectory, ConversationModelError, CopySyncStatus,
    DefaultSupportAuthPolicy, DefaultSupportRoutePolicy, DeliveryJob, DeliveryJobKind,
    DeliveryStepOutcome, DialogActionOutcome, DialogFormOutcome, DialogSessionState,
    DiscordOptions, DiscordThreadBinding, DiscordThreadRouter, EphemeralSignal, EphemeralSignalBus,
    EphemeralSignalKind, FileIdCache, FileIdCacheKey, FormCapability, FormValidationError, Grant,
    IdentityLinker, IntegrationId, InvalidChannelId, LinkError, LinkToken,
    LinkedAccountMigrationReport, MediaCacheKey, MessageCopy, OmniActor, OmniAttachment,
    OmniAttachmentKind, OmniBot, OmniButton, OmniButtonRow, OmniButtonStyle, OmniChannel,
    OmniChannelAdapter, OmniCommand, OmniCommandError, OmniCommandSpec, OmniCommands, OmniCtx,
    OmniDialog, OmniDialogAction, OmniDialogStep, OmniError, OmniEvent, OmniForm, OmniFormField,
    OmniFormFieldKind, OmniFormSpec, OmniI18n, OmniKey, OmniMediaSource, OmniNav, OmniPushSink,
    OmniReply, OmniRichText, OmniRuntime, OmniScreen, OmniSelectOption, OmniSession,
    OmniStreamCollector, OmniStreamConfig, OmniStreamFrame, OmniStreamSpec, OmniTextSpan,
    OmniTurnResult, OmniTurnUpdate, OmniView, OrganizationId, ParticipantAccess, ParticipantRole,
    Provides, PushCopyReceipt, PushDeliveryStatus, PushReport, PushTarget, ReconcileDeliveryAction,
    RemoteCopyLink, RemoteLookupKey, RemoteMessageRef, Res, SessionSharePolicy,
    StreamingCapability, SupportAction, SupportAuthPolicy, SupportCase, SupportCaseHost,
    SupportCommand, SupportDeliveryMeta, SupportDeliveryWorker, SupportDesk, SupportDeskError,
    SupportEvent, SupportHostError, SupportPrincipal, SupportRejection, SupportRoutePolicy,
    SupportSubmitOutcome, TelegramOptions, ThreadKey, TurnScope, UnsupportedOpBehavior,
    WebCaseFrame, WebHistoryPoll, WebOptions, WebSupportSessionHub, WebTabSession,
    adapt_screen_to_capabilities, link_command_spec, omni_dialog,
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
