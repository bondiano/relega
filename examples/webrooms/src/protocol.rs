//! Versioned JSON wire protocol (`v = 2`) for authenticated rooms.
//!
//! Both client and server frames use explicit tagged enums (`"type"`), reusing
//! [`relega_room::group::RoomEvent`] directly with zero manual DTO mirroring.

use relega_room::group::{GroupRoom, RoomEvent};
use serde::{Deserialize, Serialize};

/// Current wire protocol version.
pub(crate) const PROTOCOL_VERSION: u8 = 2;

/// Maximum UTF-8 WebSocket message/frame size accepted from a client.
pub(crate) const MAX_WS_BYTES: usize = 4096;

/// Maximum JSON HTTP body size accepted by control-plane endpoints.
pub(crate) const MAX_HTTP_BYTES: usize = 4096;

/// Target scope for an incoming client command on a room WebSocket.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    Room,
    Private,
}

/// Ephemeral `BestEffort` presence/typing signal payload (never written to durable storage).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "signal", rename_all = "snake_case")]
pub(crate) enum SignalKind {
    Typing { active: bool },
}

/// Incoming client frame over `/ws/rooms/{room_id}` (`v = 2`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ClientFrame {
    /// Room or private command with optional caller-assigned stable `command_id` for idempotent retry.
    Command {
        v: u8,
        scope: Scope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command_id: Option<String>,
        text: String,
    },
    /// Contiguous stream cursor acknowledgment advancing durable subscriber progress.
    AckCursor { v: u8, ack_cursor: u64 },
    /// Ephemeral `BestEffort` typing/presence signal handled by `PresenceActor` (`SignalQueue`).
    Signal {
        v: u8,
        #[serde(flatten)]
        kind: SignalKind,
    },
}

/// Explicit retention gap signal emitted when a reconnecting cursor fell behind
/// the compacted stream window and full snapshot resynchronization is required.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct WireGap {
    pub(crate) expected_next: u64,
    pub(crate) earliest_available: u64,
    pub(crate) resync_required: bool,
}

/// Durable command receipt status distinguishing admission, completion, payload conflict, and rejection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum WireReceiptStatus {
    Accepted,
    Committed,
    Conflict,
    Rejected,
}

/// Speaker role in an isolated private bot dialog frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PrivateRole {
    User,
    Bot,
}

/// Outgoing server frame pushed over `/ws/rooms/{room_id}` (`v = 2`).
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ServerFrame {
    /// Initial snapshot and stream metadata sent once upon authorized subscription.
    Joined {
        v: u8,
        room_id: String,
        user: String,
        owner: String,
        seq: u64,
        visitors: u32,
        members: Vec<String>,
        bots: Vec<String>,
        history_gap: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        gap: Option<WireGap>,
        stream_cursor: u64,
        history: Vec<RoomEvent>,
        private_prompt: String,
    },
    /// Ordered public event committed by the room actor (replayed before live switch).
    RoomEvent {
        v: u8,
        room_id: String,
        cursor: u64,
        replayed: bool,
        #[serde(flatten)]
        entry: RoomEvent,
    },
    /// Private bot dialog entry visible only to the owning user's tabs.
    Private {
        v: u8,
        room_id: String,
        role: PrivateRole,
        text: String,
        prompt: String,
        seq: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command_id: Option<String>,
        replayed: bool,
    },
    /// Durable command receipt returned for caller-identified `v = 2` commands.
    Receipt {
        v: u8,
        room_id: String,
        scope: Scope,
        command_id: String,
        status: WireReceiptStatus,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        seq: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        reply: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    /// Ephemeral `BestEffort` room signal (typing indicator, presence).
    Signal {
        v: u8,
        room_id: String,
        user: String,
        #[serde(flatten)]
        kind: SignalKind,
    },
    /// Non-fatal structured error for the requesting socket.
    Error {
        v: u8,
        code: String,
        message: String,
    },
}

impl ServerFrame {
    pub(crate) fn joined(
        room_id: &str,
        user: &str,
        room: &GroupRoom,
        private_prompt: String,
        stream_cursor: u64,
        gap: Option<WireGap>,
    ) -> Self {
        Self::Joined {
            v: PROTOCOL_VERSION,
            room_id: room_id.to_owned(),
            user: user.to_owned(),
            owner: room.owner().to_owned(),
            seq: room.seq(),
            visitors: room.visitors(),
            members: room.members().iter().cloned().collect(),
            bots: room.bots().iter().cloned().collect(),
            history_gap: room.history_gap() || gap.is_some(),
            gap,
            stream_cursor,
            history: room.history().iter().cloned().collect(),
            private_prompt,
        }
    }

    pub(crate) fn room_event(
        room_id: &str,
        event: &RoomEvent,
        cursor: u64,
        replayed: bool,
    ) -> Self {
        Self::RoomEvent {
            v: PROTOCOL_VERSION,
            room_id: room_id.to_owned(),
            cursor,
            replayed,
            entry: event.clone(),
        }
    }

    pub(crate) fn private(
        room_id: &str,
        role: PrivateRole,
        text: String,
        prompt: String,
        seq: u64,
        command_id: Option<String>,
        replayed: bool,
    ) -> Self {
        Self::Private {
            v: PROTOCOL_VERSION,
            room_id: room_id.to_owned(),
            role,
            text,
            prompt,
            seq,
            command_id,
            replayed,
        }
    }

    pub(crate) fn receipt(
        room_id: &str,
        scope: Scope,
        command_id: String,
        status: WireReceiptStatus,
        seq: Option<u64>,
        reply: Option<String>,
        detail: Option<String>,
    ) -> Self {
        Self::Receipt {
            v: PROTOCOL_VERSION,
            room_id: room_id.to_owned(),
            scope,
            command_id,
            status,
            seq,
            reply,
            detail,
        }
    }

    pub(crate) fn signal(room_id: &str, user: &str, kind: SignalKind) -> Self {
        Self::Signal {
            v: PROTOCOL_VERSION,
            room_id: room_id.to_owned(),
            user: user.to_owned(),
            kind,
        }
    }

    pub(crate) fn error(code: &str, message: impl Into<String>) -> Self {
        Self::Error {
            v: PROTOCOL_VERSION,
            code: code.to_owned(),
            message: message.into(),
        }
    }

    pub(crate) const fn stream_cursor(&self) -> Option<u64> {
        match self {
            Self::RoomEvent { cursor, .. } => Some(*cursor),
            _ => None,
        }
    }
}

/// Summary returned by `GET /rooms` and `POST /rooms`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct RoomSummary {
    pub(crate) room_id: String,
    pub(crate) owner: String,
    pub(crate) members: Vec<String>,
    pub(crate) bots: Vec<String>,
    pub(crate) visitors: u32,
    pub(crate) seq: u64,
}

impl RoomSummary {
    pub(crate) fn from_room(room_id: &str, room: &GroupRoom) -> Self {
        Self {
            room_id: room_id.to_owned(),
            owner: room.owner().to_owned(),
            members: room.members().iter().cloned().collect(),
            bots: room.bots().iter().cloned().collect(),
            visitors: room.visitors(),
            seq: room.seq(),
        }
    }
}

/// One committed event or reply item returned by `GET /rooms/{room_id}/events`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct CommittedReply {
    pub(crate) seq: u64,
    pub(crate) payloads: Vec<String>,
}

/// Response returned by `GET /rooms/{room_id}/events?from_seq=N&scope=room|private`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct CommittedEventsResponse {
    pub(crate) room_id: String,
    pub(crate) scope: Scope,
    pub(crate) events: Vec<CommittedReply>,
}
