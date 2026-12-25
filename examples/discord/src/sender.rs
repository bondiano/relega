//! Outbound Discord REST / interaction sender abstraction and `twilight-http` driver.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use thiserror::Error;
use twilight_http::Client;
use twilight_http::error::ErrorType;
use twilight_model::channel::message::Component;
use twilight_model::channel::message::component::{ActionRow, Button, ButtonStyle};
use twilight_model::http::interaction::{
    InteractionResponse, InteractionResponseData, InteractionResponseType,
};
use twilight_model::id::Id;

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

/// Outbound delivery port implemented by [`TwilightHttpSender`] and test doubles.
pub trait DiscordSender: Send + Sync + 'static {
    /// Deliver one reply using the response mechanism specified by `reply.target`.
    fn send<'a>(
        &'a self,
        reply: &'a OutboundReply,
    ) -> Pin<Box<dyn Future<Output = Result<(), SendError>> + Send + 'a>>;
}

/// Build the `Yes` / `No` confirmation button row for `Profile::Confirm`.
pub fn build_confirm_components() -> Vec<Component> {
    vec![Component::ActionRow(ActionRow {
        id: None,
        components: vec![
            Component::Button(Button {
                custom_id: Some(CONFIRM_YES_CUSTOM_ID.to_owned()),
                disabled: false,
                emoji: None,
                id: None,
                label: Some("Yes".to_owned()),
                sku_id: None,
                style: ButtonStyle::Success,
                url: None,
            }),
            Component::Button(Button {
                custom_id: Some(CONFIRM_NO_CUSTOM_ID.to_owned()),
                disabled: false,
                emoji: None,
                id: None,
                label: Some("No".to_owned()),
                sku_id: None,
                style: ButtonStyle::Danger,
                url: None,
            }),
        ],
    })]
}

/// Production Discord REST sender backed by `twilight_http::Client`.
#[derive(Clone, Debug)]
pub struct TwilightHttpSender {
    client: Arc<Client>,
}

impl TwilightHttpSender {
    /// Wrap a configured `twilight_http::Client`.
    pub const fn new(client: Arc<Client>) -> Self {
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
                let mut req = self
                    .client
                    .create_message(Id::new(*channel_id))
                    .content(&reply.text);
                if *reply_to_message_id != 0 {
                    req = req.reply(Id::new(*reply_to_message_id));
                }
                if let Some(ref rows) = components {
                    req = req.components(rows);
                }
                req.await.map(|_| ()).map_err(|e| classify_http_error(&e))
            }
            ReplyTarget::InteractionCallback {
                application_id,
                interaction_id,
                interaction_token,
            } => {
                let response = InteractionResponse {
                    kind: InteractionResponseType::ChannelMessageWithSource,
                    data: Some(InteractionResponseData {
                        content: Some(reply.text.clone()),
                        components,
                        ..InteractionResponseData::default()
                    }),
                };
                self.client
                    .interaction(Id::new(*application_id))
                    .create_response(Id::new(*interaction_id), interaction_token, &response)
                    .await
                    .map(|_| ())
                    .map_err(|e| classify_http_error(&e))
            }
            ReplyTarget::ComponentUpdate {
                application_id,
                interaction_id,
                interaction_token,
                ..
            } => {
                let response = InteractionResponse {
                    kind: InteractionResponseType::UpdateMessage,
                    data: Some(InteractionResponseData {
                        content: Some(reply.text.clone()),
                        components: Some(components.unwrap_or_default()),
                        ..InteractionResponseData::default()
                    }),
                };
                self.client
                    .interaction(Id::new(*application_id))
                    .create_response(Id::new(*interaction_id), interaction_token, &response)
                    .await
                    .map(|_| ())
                    .map_err(|e| classify_http_error(&e))
            }
        }
    }
}

impl DiscordSender for TwilightHttpSender {
    fn send<'a>(
        &'a self,
        reply: &'a OutboundReply,
    ) -> Pin<Box<dyn Future<Output = Result<(), SendError>> + Send + 'a>> {
        Box::pin(self.send_inner(reply))
    }
}

fn classify_http_error(err: &twilight_http::Error) -> SendError {
    let summary = err.to_string();
    match err.kind() {
        ErrorType::RequestTimedOut | ErrorType::RequestError | ErrorType::RequestCanceled => {
            SendError::ResponseLost(summary)
        }
        ErrorType::Response { status, .. } if status.get() == 429 || status.get() >= 500 => {
            SendError::Retryable(summary)
        }
        _ => SendError::Permanent(summary),
    }
}
