//! Versioned JSON wire protocol (`v = 1`) and WebSocket close codes for A3 rooms.

use relega_room::group::{Author, EventKind, GroupRoom, RoomEvent};
use serde::{Deserialize, Serialize};

/// Current wire protocol version.
pub(crate) const PROTOCOL_VERSION: u8 = 1;

/// Maximum UTF-8 WebSocket message/frame size accepted from a client.
pub(crate) const MAX_WS_BYTES: usize = 2048;

/// Maximum JSON HTTP body size accepted by control-plane endpoints.
pub(crate) const MAX_HTTP_BYTES: usize = 4096;

/// WebSocket close code sent when membership in the room is revoked.
pub(crate) const CLOSE_REVOKED: u16 = 4003;

/// WebSocket close code sent when a slow subscriber falls behind its bounded queue.
pub(crate) const CLOSE_SLOW_CONSUMER: u16 = 4008;

/// WebSocket close code sent during graceful server shutdown.
pub(crate) const CLOSE_GOING_AWAY: u16 = 1001;

/// Target scope for an incoming client frame on a room WebSocket.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Scope {
    Room,
    Private,
}

/// Incoming client frame over `/ws/rooms/{room_id}`.
#[derive(Clone, Debug, Deserialize, Serialize)]
pub(crate) struct ClientFrame {
    pub(crate) v: u8,
    pub(crate) scope: Scope,
    pub(crate) text: String,
}

/// Author descriptor in serialized room events.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum WireAuthor {
    User { id: String },
    Bot { id: String },
    System,
}

/// Public room event payload in serialized room events.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum WireEventKind {
    Message {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        in_reply_to: Option<u64>,
    },
    MemberJoined {
        user: String,
    },
    MemberRevoked {
        user: String,
    },
}

/// One ordered public room event on the wire.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
pub(crate) struct WireRoomEvent {
    pub(crate) seq: u64,
    pub(crate) author: WireAuthor,
    pub(crate) event: WireEventKind,
}

impl From<&RoomEvent> for WireRoomEvent {
    fn from(event: &RoomEvent) -> Self {
        let author = match &event.author {
            Author::User(id) => WireAuthor::User { id: id.clone() },
            Author::Bot(id) => WireAuthor::Bot { id: id.clone() },
            Author::System => WireAuthor::System,
        };
        let kind = match &event.kind {
            EventKind::Message { text, in_reply_to } => WireEventKind::Message {
                text: text.clone(),
                in_reply_to: *in_reply_to,
            },
            EventKind::MemberJoined { user } => WireEventKind::MemberJoined { user: user.clone() },
            EventKind::MemberRevoked { user } => {
                WireEventKind::MemberRevoked { user: user.clone() }
            }
        };
        Self {
            seq: event.seq,
            author,
            event: kind,
        }
    }
}

/// Speaker role in an isolated private bot dialog frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PrivateRole {
    User,
    Bot,
}

/// Outgoing server frame pushed over `/ws/rooms/{room_id}`.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub(crate) enum ServerFrame {
    /// Initial snapshot and retained public tail sent once upon authorized subscription.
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
        history: Vec<WireRoomEvent>,
        private_prompt: String,
    },
    /// Live ordered public event committed by the room actor.
    RoomEvent {
        v: u8,
        room_id: String,
        #[serde(flatten)]
        entry: WireRoomEvent,
    },
    /// Private bot dialog entry visible only to the owning user's tabs.
    Private {
        v: u8,
        room_id: String,
        role: PrivateRole,
        text: String,
        prompt: String,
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
            history_gap: room.history_gap(),
            history: room.history().iter().map(WireRoomEvent::from).collect(),
            private_prompt,
        }
    }

    pub(crate) fn room_event(room_id: &str, event: &RoomEvent) -> Self {
        Self::RoomEvent {
            v: PROTOCOL_VERSION,
            room_id: room_id.to_owned(),
            entry: WireRoomEvent::from(event),
        }
    }

    pub(crate) fn private(room_id: &str, role: PrivateRole, text: String, prompt: String) -> Self {
        Self::Private {
            v: PROTOCOL_VERSION,
            room_id: room_id.to_owned(),
            role,
            text,
            prompt,
        }
    }

    pub(crate) fn error(code: &str, message: impl Into<String>) -> Self {
        Self::Error {
            v: PROTOCOL_VERSION,
            code: code.to_owned(),
            message: message.into(),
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
