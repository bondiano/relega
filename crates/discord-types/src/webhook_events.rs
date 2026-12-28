//! Discord Application Webhook Events API payload types (`PING` + 6 event kinds).

use alloc::string::String;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::generated::gateway_info::ApplicationWebhookEventKind;
use crate::snowflake::ApplicationId;

/// Top-level payload sent by Discord to an Application Webhook Events URL.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebhookEventPayload {
    /// Schema version (`1`).
    pub version: u8,
    /// Target Discord application ID.
    pub application_id: ApplicationId,
    /// `0` for `PING`, `1` for `EVENT`.
    #[serde(rename = "type")]
    pub kind: u8,
    /// Event body (present when `kind == 1`).
    #[serde(default)]
    pub event: Option<WebhookEventBody>,
}

impl WebhookEventPayload {
    /// Returns `true` when this payload is a Discord webhook `PING` (`type == 0`).
    #[must_use]
    pub const fn is_ping(&self) -> bool {
        self.kind == 0
    }
}

/// Event wrapper inside [`WebhookEventPayload`].
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct WebhookEventBody {
    /// Wire event type string (e.g. `"APPLICATION_AUTHORIZED"`).
    #[serde(rename = "type")]
    pub event_type: String,
    /// ISO-8601 timestamp when Discord generated the event.
    pub timestamp: String,
    /// Event-specific JSON payload.
    #[serde(default)]
    pub data: Option<Value>,
}

impl WebhookEventBody {
    /// Parse `event_type` into a typed [`ApplicationWebhookEventKind`].
    #[must_use]
    pub fn kind(&self) -> ApplicationWebhookEventKind {
        ApplicationWebhookEventKind::from_wire_name(&self.event_type)
    }
}
