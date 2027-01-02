//! Omni-channel shared actor runtime unifying Telegram, Discord, and Web behind one
//! typed actor, async DI/grant handlers, durable outbox streaming, proactive push,
//! `BgManager`, `FileIdCache`, and live polling/gateway/webhook runners.

pub mod adapter;
pub mod bot;
pub mod channel;
pub mod dialog;
pub mod event;
pub mod form;
pub mod i18n;
#[cfg(feature = "inspect")]
pub mod inspect_bridge;
pub mod prelude;
pub mod runners;
pub mod runtime;
pub mod stream;
pub mod support;
mod sync;
pub mod ui;

pub use adapter::{
    ChannelCapabilities, FormCapability, OmniChannelAdapter, StreamingCapability,
    adapt_screen_to_capabilities,
};
pub use bot::{OmniBot, OmniSession};
pub use channel::{
    AccountRecord, BindingVisibility, CaseParticipant, ChannelId, ChannelPeer, ChannelUserId,
    ChatBinding, ConversationCase, ConversationDirectory, ConversationModelError, CopySyncStatus,
    IdentityLinker, IntegrationId, InvalidChannelId, LinkError, LinkToken, LinkedPeersRecord,
    MAX_CHANNEL_ID_LEN, MessageCopy, OmniChannel, OmniKey, OrganizationId, ParticipantAccess,
    ParticipantRole, PushTarget, SessionSharePolicy, ThreadKey,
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
#[cfg(feature = "inspect")]
pub use inspect_bridge::{OmniChannelsInspectAdapter, OmniSupportInspectAdapter};
pub use relega_core::bot::Provides;
pub use relega_core::router::{Grant, Res};
pub use relega_core::scope::TurnScope;
pub use relega_flow::{
    BgDialogCommand, BgDialogOp, BgDialogResult, BgError, BgMailboxTarget, BgManager, BgUpdateMode,
};
pub use relega_macros::{OmniCommands, OmniForm, omni_dialog};
pub use relega_storage::{FileIdCache, FileIdCacheConfig, FileIdCacheKey, MediaCacheKey};
pub use runtime::{
    ActiveStreamSummary, LinkedAccountSummary, OmniActor, OmniChannelTelemetry,
    OmniChannelsSnapshot, OmniCtx, OmniError, OmniFuture, OmniPushSink, OmniReply, OmniRuntime,
    OmniTurnResult, OmniTurnUpdate, PushCopyReceipt, PushDeliveryStatus, PushReport,
    web_event_from_json,
};
pub use stream::{OmniStreamCollector, OmniStreamConfig, OmniStreamFrame, OmniStreamSpec};
pub use support::{
    CaseMessage, CaseStatus, DeliveryJob, DeliveryStepOutcome, DiscordThreadBinding,
    DiscordThreadRouter, ReconcileDeliveryAction, RemoteCopyLink, RemoteLookupKey,
    RemoteMessageRef, SupportCase, SupportCaseHost, SupportCommand, SupportDeliveryMeta,
    SupportDeliveryWorker, SupportEvent, SupportHostError, SupportRejection, SupportSubmitOutcome,
    WebCaseFrame, WebHistoryPoll, WebSupportSessionHub, WebTabSession,
};
pub use ui::{
    ChannelOptionExt, ChannelOptions, DiscordOptions, OmniAttachment, OmniAttachmentKind,
    OmniButton, OmniButtonStyle, OmniForm, OmniFormField, OmniFormFieldKind, OmniMediaSource,
    OmniRichText, OmniScreen, OmniSelectOption, OmniTextSpan, TelegramOptions, WebOptions,
};

#[cfg(feature = "telegram")]
pub use runtime::{TelegramCallbackInfo, telegram_callback_info, telegram_event_from_update};
#[cfg(feature = "discord")]
pub use runtime::{
    discord_event_from_interaction, discord_event_from_message, discord_event_from_reaction,
};
