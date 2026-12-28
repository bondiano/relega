//! Outbound Discord REST / interaction sender abstraction backed by Relega's native
//! `relega-discord-reqwest` client (zero `twilight`).

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use relega_discord::ui;
use relega_discord_client::requests::{CreateInteractionResponse, CreateMessage};
use relega_discord_client::{ClientError, DiscordErrorKind};
use relega_discord_reqwest::{Discord, TransportError};
use relega_discord_types::components::MessageComponent;
use relega_discord_types::models::{
    CreateInteractionResponseBodyUnion, CreateMessageInteractionCallbackRequest,
    IncomingWebhookInteractionRequest, IncomingWebhookUpdateForInteractionCallbackRequestPartial,
    InteractionCallbackTypes, MessageCreateRequest, MessageReferenceRequest,
    UpdateMessageInteractionCallbackRequest,
};
use relega_discord_types::{ChannelId, InteractionId, MessageId, Patch};
use thiserror::Error;

use crate::events::{
    CONFIRM_NO_CUSTOM_ID, CONFIRM_YES_CUSTOM_ID, OutboundReply, ReplyButtons, ReplyTarget,
};

/// Result error from attempting to deliver one [`OutboundReply`] to Discord.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
pub enum SendError {
    /// Transport dropped or timed out after request transmission; remote delivery is ambiguous.
    #[error("discord response lost after send: {0}")]
    ResponseLost(String),
    /// Known transient failure (e.g. rate limit or upstream 5xx) before acceptance.
    #[error("retryable discord error: {0}")]
    Retryable(String),
    /// Non-retryable client or permission rejection (e.g. HTTP 400/403/404).
    #[error("permanent discord error: {0}")]
    Permanent(String),
}

/// Outbound delivery port implemented by [`NativeDiscordSender`] and test doubles.
pub trait DiscordSender: Send + Sync + 'static {
    /// Deliver one reply using the response mechanism specified by `reply.target`.
    fn send<'a>(
        &'a self,
        reply: &'a OutboundReply,
    ) -> Pin<Box<dyn Future<Output = Result<(), SendError>> + Send + 'a>>;
}

/// Build the `Yes` / `No` confirmation button row using `relega_discord::ui!`.
pub fn build_confirm_components() -> Vec<MessageComponent> {
    ui! {
        row {
            button(success, CONFIRM_YES_CUSTOM_ID, "Yes"),
            button(danger, CONFIRM_NO_CUSTOM_ID, "No"),
        }
    }
}

/// Production Discord REST sender backed by `relega_discord_reqwest::Discord`.
#[derive(Clone, Debug)]
pub struct NativeDiscordSender {
    client: Arc<Discord>,
}

impl NativeDiscordSender {
    /// Wrap a configured native Relega Discord REST client.
    pub const fn new(client: Arc<Discord>) -> Self {
        Self { client }
    }

    async fn send_inner(&self, reply: &OutboundReply) -> Result<(), SendError> {
        let components = match reply.buttons {
            ReplyButtons::None => None,
            ReplyButtons::ConfirmYesNo => Some(build_confirm_components()),
        };

        match &reply.target {
            ReplyTarget::ChannelMessage {
                channel_id,
                reply_to_message_id,
            } => {
                let message_reference = if *reply_to_message_id == 0 {
                    None
                } else {
                    Some(MessageReferenceRequest {
                        channel_id: Some(ChannelId::new(*channel_id).into()),
                        fail_if_not_exists: Some(false),
                        guild_id: None,
                        message_id: MessageId::new(*reply_to_message_id).into(),
                        r#type: None,
                    })
                };
                let body = MessageCreateRequest {
                    content: Some(reply.text.clone()),
                    components,
                    message_reference,
                    ..Default::default()
                };
                self.client
                    .execute(CreateMessage::new(ChannelId::new(*channel_id), body))
                    .await
                    .map(|_| ())
                    .map_err(|e| classify_client_error(&e))
            }
            ReplyTarget::InteractionCallback {
                interaction_id,
                interaction_token,
                ..
            } => {
                let body = CreateInteractionResponseBodyUnion::CreateMessageInteractionCallback(
                    CreateMessageInteractionCallbackRequest {
                        data: Some(IncomingWebhookInteractionRequest {
                            content: Some(reply.text.clone()),
                            components,
                            ..Default::default()
                        }),
                        r#type: InteractionCallbackTypes::ChannelMessageWithSource,
                    },
                );
                self.client
                    .execute(CreateInteractionResponse::new(
                        InteractionId::new(*interaction_id),
                        interaction_token.clone(),
                        body,
                    ))
                    .await
                    .map(|_| ())
                    .map_err(|e| classify_client_error(&e))
            }
            ReplyTarget::ComponentUpdate {
                interaction_id,
                interaction_token,
                ..
            } => {
                let body = CreateInteractionResponseBodyUnion::UpdateMessageInteractionCallback(
                    UpdateMessageInteractionCallbackRequest {
                        data: Patch::Set(
                            IncomingWebhookUpdateForInteractionCallbackRequestPartial {
                                content: Patch::Set(reply.text.clone()),
                                components: Patch::Set(components.unwrap_or_default()),
                                ..Default::default()
                            },
                        ),
                        r#type: InteractionCallbackTypes::UpdateMessage,
                    },
                );
                self.client
                    .execute(CreateInteractionResponse::new(
                        InteractionId::new(*interaction_id),
                        interaction_token.clone(),
                        body,
                    ))
                    .await
                    .map(|_| ())
                    .map_err(|e| classify_client_error(&e))
            }
        }
    }
}

impl DiscordSender for NativeDiscordSender {
    fn send<'a>(
        &'a self,
        reply: &'a OutboundReply,
    ) -> Pin<Box<dyn Future<Output = Result<(), SendError>> + Send + 'a>> {
        Box::pin(self.send_inner(reply))
    }
}

fn classify_client_error(err: &ClientError<TransportError>) -> SendError {
    let summary = err.to_string();
    match err {
        ClientError::Transport(TransportError::Timeout | TransportError::Network) => {
            SendError::ResponseLost(summary)
        }
        ClientError::Transport(TransportError::Connect) => SendError::Retryable(summary),
        ClientError::Api(api)
            if matches!(
                api.kind(),
                DiscordErrorKind::RateLimited | DiscordErrorKind::ServerError
            ) =>
        {
            SendError::Retryable(summary)
        }
        _ => SendError::Permanent(summary),
    }
}
