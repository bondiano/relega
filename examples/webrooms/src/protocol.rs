//! Versioned JSON wire protocol (`v = 2`) and WebSocket close codes for authenticated rooms.
//!
//! Covers room/private command frames with optional caller-assigned `command_id`,
//! contiguous cursor acknowledgments, retention-gap signals, durable receipts,
//! and dedicated close codes (`4003` revoked, `4008` slow consumer, `1001` shutdown).

use relega_room::group::{Author, EventKind, GroupRoom, RoomEvent};
use serde::{Deserialize, Serialize};

/// Current wire protocol version supporting authenticated rooms, command receipts,
/// and resumable stream replay.
pub(crate) const PROTOCOL_VERSION: u8 = 2;

/// Maximum UTF-8 WebSocket message/frame size accepted from a client.
pub(crate) const MAX_WS_BYTES: usize = 4096;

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

/// Incoming client frame over `/ws/rooms/{room_id}` (`v = 2`).
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(untagged)]
pub(crate) enum ClientFrame {
    /// Contiguous stream cursor acknowledgment advancing durable subscriber progress.
    AckCursor { v: u8, ack_cursor: u64 },
    /// Room or private command with optional caller-assigned stable `command_id` for idempotent retry.
    Command {
        v: u8,
        scope: Scope,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command_id: Option<String>,
        text: String,
    },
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

impl WireRoomEvent {
    pub(crate) fn to_domain(&self) -> RoomEvent {
        let author = match &self.author {
            WireAuthor::User { id } => Author::User(id.clone()),
            WireAuthor::Bot { id } => Author::Bot(id.clone()),
            WireAuthor::System => Author::System,
        };
        let kind = match &self.event {
            WireEventKind::Message { text, in_reply_to } => EventKind::Message {
                text: text.clone(),
                in_reply_to: *in_reply_to,
            },
            WireEventKind::MemberJoined { user } => EventKind::MemberJoined { user: user.clone() },
            WireEventKind::MemberRevoked { user } => {
                EventKind::MemberRevoked { user: user.clone() }
            }
        };
        RoomEvent {
            seq: self.seq,
            author,
            kind,
        }
    }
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
        history: Vec<WireRoomEvent>,
        private_prompt: String,
    },
    /// Ordered public event committed by the room actor (replayed before live switch).
    RoomEvent {
        v: u8,
        room_id: String,
        cursor: u64,
        replayed: bool,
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
        seq: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        command_id: Option<String>,
        replayed: bool,
    },
    /// Durable command receipt returned for caller-identified `v = 2` commands,
    /// allowing clients to distinguish pending admission, committed replay, and payload conflict.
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
            history: room.history().iter().map(WireRoomEvent::from).collect(),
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
            entry: WireRoomEvent::from(event),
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

/// One committed event or reply item returned by `GET /rooms/{room_id}/events`
/// for disconnected clients catching up by sequence number.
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
