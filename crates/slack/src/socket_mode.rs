//! Slack Socket Mode WebSocket frame codec and live reconnect driver (`apps.connections.open`).

use std::future::Future;
use std::time::Duration;

use futures_util::{SinkExt as _, StreamExt as _};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::sleep;
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tracing::{debug, info, warn};

use crate::client::{SlackClient, SlackError, SlackTransport};
use crate::types::{
    SlackAppToken, SlackEventsEnvelope, SlackInteractionPayload, SlackSlashCommand,
};

/// Raw Socket Mode WebSocket envelope received from Slack.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SocketModeEnvelope {
    /// Envelope type (`"hello"`, `"disconnect"`, `"events_api"`, `"interactive"`, `"slash_commands"`).
    #[serde(rename = "type")]
    pub kind: String,
    /// Mandatory acknowledgment ID echoed back immediately as `{"envelope_id": "..."}`.
    #[serde(default)]
    pub envelope_id: Option<String>,
    /// Optional event/interaction/command payload JSON.
    #[serde(default)]
    pub payload: Option<Value>,
    /// Optional disconnect reason (`"warning"`, `"refresh_requested"`, `"link_disabled"`).
    #[serde(default)]
    pub reason: Option<String>,
}

/// Decoded Socket Mode frame ready for application dispatch or connection control.
#[derive(Clone, Debug, PartialEq)]
pub enum SocketModeFrame {
    /// Initial handshake greeting.
    Hello,
    /// Server requested graceful reconnect.
    Disconnect {
        /// Optional Slack disconnect reason.
        reason: Option<String>,
    },
    /// Events API delivery (`event_callback`).
    Event {
        /// Envelope acknowledgment ID.
        envelope_id: String,
        /// Parsed event envelope.
        envelope: SlackEventsEnvelope,
        /// Raw JSON payload.
        raw: Value,
    },
    /// Interactive payload (`block_actions` / `view_submission`).
    Interaction {
        /// Envelope acknowledgment ID.
        envelope_id: String,
        /// Parsed interaction payload.
        payload: SlackInteractionPayload,
        /// Raw JSON payload.
        raw: Value,
    },
    /// Slash command delivery (`/cmd ...`).
    SlashCommand {
        /// Envelope acknowledgment ID.
        envelope_id: String,
        /// Parsed slash command.
        command: SlackSlashCommand,
        /// Raw JSON payload.
        raw: Value,
    },
    /// Unrecognized frame type (still `ACKed` when `envelope_id` is present).
    Unknown {
        /// Frame type string.
        kind: String,
        /// Optional acknowledgment ID.
        envelope_id: Option<String>,
    },
}

/// Parse one JSON text frame received over Slack Socket Mode WebSocket.
///
/// # Errors
/// Returns [`SlackError::Json`] if `raw_text` or an inner payload fails JSON decoding.
pub fn decode_socket_mode_frame(raw_text: &str) -> Result<SocketModeFrame, SlackError> {
    let env: SocketModeEnvelope = serde_json::from_str(raw_text)?;
    match env.kind.as_str() {
        "hello" => Ok(SocketModeFrame::Hello),
        "disconnect" => Ok(SocketModeFrame::Disconnect { reason: env.reason }),
        "events_api" => {
            let envelope_id = env.envelope_id.unwrap_or_default();
            let raw = env.payload.unwrap_or(Value::Null);
            let envelope: SlackEventsEnvelope = serde_json::from_value(raw.clone())?;
            Ok(SocketModeFrame::Event {
                envelope_id,
                envelope,
                raw,
            })
        }
        "interactive" => {
            let envelope_id = env.envelope_id.unwrap_or_default();
            let raw = env.payload.unwrap_or(Value::Null);
            let payload: SlackInteractionPayload = serde_json::from_value(raw.clone())?;
            Ok(SocketModeFrame::Interaction {
                envelope_id,
                payload,
                raw,
            })
        }
        "slash_commands" => {
            let envelope_id = env.envelope_id.unwrap_or_default();
            let raw = env.payload.unwrap_or(Value::Null);
            let command: SlackSlashCommand = serde_json::from_value(raw.clone())?;
            Ok(SocketModeFrame::SlashCommand {
                envelope_id,
                command,
                raw,
            })
        }
        other => Ok(SocketModeFrame::Unknown {
            kind: other.to_owned(),
            envelope_id: env.envelope_id,
        }),
    }
}

/// Build the mandatory Socket Mode acknowledgment JSON frame for `envelope_id`.
#[must_use]
pub fn socket_mode_ack_json(envelope_id: &str, response_payload: Option<&Value>) -> String {
    match response_payload {
        Some(payload) => json!({
            "envelope_id": envelope_id,
            "payload": payload,
        })
        .to_string(),
        None => json!({ "envelope_id": envelope_id }).to_string(),
    }
}

/// Configuration for [`run_socket_mode`].
#[derive(Clone, Debug)]
pub struct SocketModeConfig {
    /// App-level token (`xapp-...`) with `connections:write` scope.
    pub app_token: SlackAppToken,
    /// Initial reconnect backoff delay (default: 1s).
    pub reconnect_base_delay: Duration,
    /// Maximum reconnect backoff delay (default: 30s).
    pub reconnect_max_delay: Duration,
}

impl SocketModeConfig {
    /// Build a Socket Mode configuration with default reconnect backoff (1s..30s).
    #[must_use]
    pub const fn new(app_token: SlackAppToken) -> Self {
        Self {
            app_token,
            reconnect_base_delay: Duration::from_secs(1),
            reconnect_max_delay: Duration::from_secs(30),
        }
    }
}

/// Run the live Slack Socket Mode WebSocket loop until `shutdown` resolves.
///
/// Automatically negotiates fresh `wss://` URLs via `apps.connections.open`, ACKs every
/// received `envelope_id`, handles Slack `disconnect` refresh notices, and reconnects with
/// bounded exponential backoff on transient failures.
///
/// # Errors
/// Returns [`SlackError`] only if initial token authentication fails unrecoverably when configured.
pub async fn run_socket_mode<T, H, HFut, S>(
    client: &SlackClient<T>,
    config: SocketModeConfig,
    mut on_frame: H,
    shutdown: S,
) -> Result<(), SlackError>
where
    T: SlackTransport,
    H: FnMut(SocketModeFrame) -> HFut,
    HFut: Future<Output = Option<Value>>,
    S: Future<Output = ()>,
{
    tokio::pin!(shutdown);
    let mut backoff = config.reconnect_base_delay;

    loop {
        let open_res = tokio::select! {
            () = &mut shutdown => return Ok(()),
            res = client.apps_connections_open(&config.app_token) => res,
        };
        let wss_url = match open_res {
            Ok(resp) => resp.url,
            Err(err) => {
                warn!(error = %err, "apps.connections.open failed; backing off");
                tokio::select! {
                    () = &mut shutdown => return Ok(()),
                    () = sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(config.reconnect_max_delay);
                continue;
            }
        };

        let connect_res = tokio::select! {
            () = &mut shutdown => return Ok(()),
            res = connect_async(&wss_url) => res,
        };
        let (mut ws, _) = match connect_res {
            Ok(pair) => {
                info!("connected to Slack Socket Mode");
                backoff = config.reconnect_base_delay;
                pair
            }
            Err(err) => {
                warn!(error = %err, "Slack Socket Mode WebSocket connect failed; backing off");
                tokio::select! {
                    () = &mut shutdown => return Ok(()),
                    () = sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(config.reconnect_max_delay);
                continue;
            }
        };

        loop {
            let next_msg = tokio::select! {
                () = &mut shutdown => {
                    let _ = ws.close(None).await;
                    return Ok(());
                }
                msg = ws.next() => msg,
            };
            let Some(msg_res) = next_msg else {
                warn!("Slack Socket Mode stream closed; reconnecting");
                break;
            };
            match msg_res {
                Ok(Message::Text(text)) => match decode_socket_mode_frame(text.as_str()) {
                    Ok(SocketModeFrame::Hello) => debug!("Slack Socket Mode hello received"),
                    Ok(SocketModeFrame::Disconnect { reason }) => {
                        info!(?reason, "Slack requested Socket Mode reconnect");
                        break;
                    }
                    Ok(frame) => {
                        let env_id = frame_envelope_id(&frame).map(str::to_owned);
                        let resp_payload = on_frame(frame).await;
                        if let Some(id) = env_id
                            && !id.is_empty()
                        {
                            let ack = socket_mode_ack_json(&id, resp_payload.as_ref());
                            if let Err(err) = ws.send(Message::Text(ack.into())).await {
                                warn!(error = %err, "failed to send Socket Mode ACK");
                                break;
                            }
                        }
                    }
                    Err(err) => warn!(error = %err, "failed to decode Socket Mode frame"),
                },
                Ok(Message::Ping(payload)) => {
                    if let Err(err) = ws.send(Message::Pong(payload)).await {
                        warn!(error = %err, "failed to send Socket Mode pong");
                        break;
                    }
                }
                Ok(Message::Close(_)) => {
                    info!("Slack Socket Mode closed by remote; reconnecting");
                    break;
                }
                Ok(_) => {}
                Err(err) => {
                    warn!(error = %err, "Slack Socket Mode read error; reconnecting");
                    break;
                }
            }
        }
    }
}

fn frame_envelope_id(frame: &SocketModeFrame) -> Option<&str> {
    match frame {
        SocketModeFrame::Event { envelope_id, .. }
        | SocketModeFrame::Interaction { envelope_id, .. }
        | SocketModeFrame::SlashCommand { envelope_id, .. } => Some(envelope_id.as_str()),
        SocketModeFrame::Unknown { envelope_id, .. } => envelope_id.as_deref(),
        SocketModeFrame::Hello | SocketModeFrame::Disconnect { .. } => None,
    }
}
