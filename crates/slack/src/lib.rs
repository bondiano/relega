//! Native Slack adapter for Relega (`relega-omni`).
//!
//! Provides transport-agnostic Web API calls ([`client`]), Block Kit & Modal renderers
//! ([`block_kit`]), constant-time HMAC-SHA256 Events API / Interactions Axum routers
//! (`events` feature), WebSocket Socket Mode (`socket-mode` feature), and `SlackChannelAdapter`
//! (`omni` feature) implementing `relega_omni::OmniChannelAdapter` (`ChannelId::SLACK`) with
//! coalesced `chat.update` streaming and HITL approval cards.

pub mod block_kit;
pub mod client;
#[cfg(feature = "events")]
pub mod events;
#[cfg(feature = "omni")]
pub mod omni;
#[cfg(feature = "socket-mode")]
pub mod socket_mode;
pub mod types;

pub use block_kit::{
    SLACK_MAX_ACTIONS_PER_BLOCK, SLACK_MAX_HEADER_CHARS, SLACK_MAX_SECTION_CHARS, button_element,
    divider_block, escape_mrkdwn, header_block, section_mrkdwn_block,
};
#[cfg(feature = "omni")]
pub use block_kit::{render_form_modal_view, render_rich_text_mrkdwn, render_screen_blocks};
pub use client::{
    DEFAULT_MAX_FILE_BYTES, DEFAULT_SLACK_API_BASE, SlackClient, SlackError, SlackFuture,
    SlackTransport,
};
#[cfg(feature = "client")]
pub use client::{ReqwestSlackTransport, SlackHttpConfig};
#[cfg(feature = "events")]
pub use events::{
    DEFAULT_MAX_TIMESTAMP_SKEW, SLACK_SIGNATURE_HEADER, SLACK_TIMESTAMP_HEADER,
    SlackSignatureError, SlackWebhookConfig, SlackWebhookDispatch, compute_slack_signature,
    parse_form_urlencoded, slack_webhook_router, verify_slack_signature,
};
#[cfg(feature = "omni")]
pub use omni::{
    SlackChannelAdapter, slack_event_from_envelope, slack_event_from_interaction,
    slack_event_from_slash_command,
};
#[cfg(feature = "socket-mode")]
pub use socket_mode::{
    SocketModeConfig, SocketModeEnvelope, SocketModeFrame, decode_socket_mode_frame,
    run_socket_mode, socket_mode_ack_json,
};
pub use types::{
    AssistantSetStatusRequest, AuthTestResponse, OpenViewRequest, PostEphemeralRequest,
    PostMessageRequest, SlackApiEnvelope, SlackAppToken, SlackBlockAction, SlackBotToken,
    SlackChannelRef, SlackEvent, SlackEventsEnvelope, SlackFile, SlackInteractionPayload,
    SlackMessageReceipt, SlackOptions, SlackReactionItem, SlackSigningSecret, SlackSlashCommand,
    SlackSubmittedView, SlackTeamRef, SlackUserRef, SocketModeOpenResponse, UpdateMessageRequest,
};
