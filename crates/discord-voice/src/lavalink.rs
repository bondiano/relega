//! Pure-Rust Lavalink v4 REST + WebSocket client (zero C/FFI).
//!
//! Offloads audio decoding, transcoding, playlists, filters, and DAVE-ready voice streaming to
//! a Lavalink v4 server while exposing strongly typed Relega models over HTTP + WebSocket.

use std::fmt;

use futures_util::StreamExt as _;
use relega_discord_types::{GuildId, UserId};
use reqwest::Client as HttpClient;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;
use tokio_tungstenite::connect_async;
use tokio_tungstenite::tungstenite::Message as WsMessage;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use url::Url;

/// Connection settings for a Lavalink v4 node.
#[derive(Clone)]
pub struct LavalinkConfig {
    /// Base HTTP URL of the Lavalink node (e.g. `"http://127.0.0.1:2333"`).
    pub base_url: String,
    /// Shared node password sent in the `Authorization` header.
    pub password: String,
    /// Discord bot user snowflake sent in the `User-Id` header.
    pub user_id: UserId,
    /// Client identification header (`Client-Name`).
    pub client_name: String,
    /// Optional previous `Session-Id` to resume an existing Lavalink session.
    pub resume_session_id: Option<String>,
}

impl fmt::Debug for LavalinkConfig {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LavalinkConfig")
            .field("base_url", &self.base_url)
            .field("password", &"[REDACTED]")
            .field("user_id", &self.user_id)
            .field("client_name", &self.client_name)
            .field("resume_session_id", &self.resume_session_id)
            .finish()
    }
}

/// Errors produced by [`LavalinkClient`].
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum LavalinkError {
    /// Invalid node URL.
    #[error("invalid Lavalink URL: {0}")]
    InvalidUrl(#[from] url::ParseError),
    /// HTTP transport failure.
    #[error("Lavalink HTTP error: {0}")]
    Http(#[from] reqwest::Error),
    /// Non-2xx response returned by the Lavalink REST API.
    #[error("Lavalink API status {status}: {body}")]
    Api {
        /// HTTP status code.
        status: u16,
        /// Raw error response body.
        body: String,
    },
    /// WebSocket connection or I/O error.
    #[error("Lavalink WebSocket error: {0}")]
    WebSocket(String),
    /// JSON decoding error.
    #[error("Lavalink JSON decode error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Decoded Lavalink v4 track object.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LavalinkTrack {
    /// Base64-encoded Lavalink track binary.
    pub encoded: String,
    /// Track metadata.
    pub info: LavalinkTrackInfo,
}

/// Metadata for a [`LavalinkTrack`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LavalinkTrackInfo {
    /// Source-specific track identifier.
    pub identifier: String,
    /// Whether the track supports seeking.
    pub is_seekable: bool,
    /// Track author / channel name.
    pub author: String,
    /// Track length in milliseconds.
    pub length: u64,
    /// Whether the track is a live stream.
    pub is_stream: bool,
    /// Starting playback position in milliseconds.
    pub position: u64,
    /// Track title.
    pub title: String,
    /// Optional source URI.
    #[serde(default)]
    pub uri: Option<String>,
    /// Source plugin name (e.g. `"youtube"`, `"http"`).
    pub source_name: String,
}

/// Result of `GET /v4/loadtracks`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "loadType", content = "data", rename_all = "camelCase")]
pub enum LoadResult {
    /// A single resolved track.
    Track(LavalinkTrack),
    /// A playlist with info and tracks.
    Playlist {
        /// Playlist info JSON.
        info: Value,
        /// Playlist tracks.
        tracks: Vec<LavalinkTrack>,
    },
    /// Search result list.
    Search(Vec<LavalinkTrack>),
    /// Nothing matched the query.
    Empty {},
    /// Lavalink returned a load exception.
    Error(Value),
}

/// Discord voice server state forwarded into Lavalink's `PATCH /v4/sessions/{id}/players/{guild}`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LavalinkVoiceState {
    /// Voice token from Discord `VOICE_SERVER_UPDATE`.
    pub token: String,
    /// Voice endpoint from Discord `VOICE_SERVER_UPDATE`.
    pub endpoint: String,
    /// Session ID from Discord `VOICE_STATE_UPDATE`.
    pub session_id: String,
}

/// Request body for `PATCH /v4/sessions/{id}/players/{guild_id}`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LavalinkPlayerUpdate {
    /// Optional encoded track to start playing.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track: Option<LavalinkTrackUpdate>,
    /// Optional playback seek position in milliseconds.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<u64>,
    /// Optional playback volume (`0..=1000`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub volume: Option<u16>,
    /// Optional pause flag.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused: Option<bool>,
    /// Optional voice state update.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub voice: Option<LavalinkVoiceState>,
    /// Optional Lavalink audio filters object.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub filters: Option<Value>,
}

/// Track selector inside [`LavalinkPlayerUpdate`].
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LavalinkTrackUpdate {
    /// Encoded track string, or `None` to stop playback.
    pub encoded: Option<String>,
}

/// Runtime player state reported in REST responses and `playerUpdate` WebSocket frames.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LavalinkPlayerState {
    /// Unix epoch timestamp in milliseconds.
    pub time: u64,
    /// Current track position in milliseconds.
    pub position: u64,
    /// Whether Lavalink is connected to Discord Voice.
    pub connected: bool,
    /// Voice WebSocket ping in milliseconds (`-1` if unknown).
    pub ping: i64,
}

/// Reason why a track ended in [`LavalinkEvent::TrackEnd`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum TrackEndReason {
    /// Played cleanly to completion.
    Finished,
    /// Failed to load audio stream.
    LoadFailed,
    /// Stopped explicitly by the bot.
    Stopped,
    /// Replaced by another track.
    Replaced,
    /// Cleaned up after inactivity.
    Cleanup,
}

/// Typed Lavalink v4 WebSocket `op: "event"` payloads.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type")]
pub enum LavalinkEvent {
    /// A track started playing.
    #[serde(rename = "TrackStartEvent")]
    TrackStart {
        /// Guild snowflake string.
        #[serde(rename = "guildId")]
        guild_id: String,
        /// Started track.
        track: LavalinkTrack,
    },
    /// A track finished or stopped.
    #[serde(rename = "TrackEndEvent")]
    TrackEnd {
        /// Guild snowflake string.
        #[serde(rename = "guildId")]
        guild_id: String,
        /// Ended track.
        track: LavalinkTrack,
        /// Reason the track ended.
        reason: TrackEndReason,
    },
    /// A track threw a playback exception.
    #[serde(rename = "TrackExceptionEvent")]
    TrackException {
        /// Guild snowflake string.
        #[serde(rename = "guildId")]
        guild_id: String,
        /// Failing track.
        track: LavalinkTrack,
        /// Exception payload.
        exception: Value,
    },
    /// A track failed to supply audio frames within the threshold.
    #[serde(rename = "TrackStuckEvent")]
    TrackStuck {
        /// Guild snowflake string.
        #[serde(rename = "guildId")]
        guild_id: String,
        /// Stuck track.
        track: LavalinkTrack,
        /// Threshold exceeded in milliseconds.
        #[serde(rename = "thresholdMs")]
        threshold_ms: u64,
    },
    /// Discord closed the Voice WebSocket behind Lavalink.
    #[serde(rename = "WebSocketClosedEvent")]
    WebSocketClosed {
        /// Guild snowflake string.
        #[serde(rename = "guildId")]
        guild_id: String,
        /// Discord voice close code (e.g. `4014`, `4017`).
        code: u16,
        /// Close reason.
        reason: String,
        /// Whether closed by Discord (`true`) or Lavalink (`false`).
        #[serde(rename = "byRemote")]
        by_remote: bool,
    },
}

/// Top-level message pushed over the Lavalink v4 WebSocket (`/v4/websocket`).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "camelCase")]
pub enum LavalinkMessage {
    /// Initial handshake providing the `session_id` required for REST player endpoints.
    Ready {
        /// Whether an existing session was resumed.
        resumed: bool,
        /// Active Lavalink session ID.
        #[serde(rename = "sessionId")]
        session_id: String,
    },
    /// Periodic player position/connection state update.
    PlayerUpdate {
        /// Guild snowflake string.
        #[serde(rename = "guildId")]
        guild_id: String,
        /// Current player state.
        state: LavalinkPlayerState,
    },
    /// Node CPU/memory/player telemetry.
    Stats(Value),
    /// Track or voice lifecycle event.
    Event(LavalinkEvent),
}

/// Async Lavalink v4 REST + WebSocket client.
#[derive(Clone, Debug)]
pub struct LavalinkClient {
    config: LavalinkConfig,
    http: HttpClient,
}

impl LavalinkClient {
    /// Construct a new [`LavalinkClient`].
    #[must_use]
    pub fn new(config: LavalinkConfig) -> Self {
        Self {
            config,
            http: HttpClient::new(),
        }
    }

    /// Resolve a track/playlist/search identifier via `GET /v4/loadtracks`.
    pub async fn load_tracks(&self, identifier: &str) -> Result<LoadResult, LavalinkError> {
        let mut url = Url::parse(&format!(
            "{}/v4/loadtracks",
            self.config.base_url.trim_end_matches('/')
        ))?;
        url.query_pairs_mut().append_pair("identifier", identifier);
        let resp = self
            .http
            .get(url)
            .header("Authorization", &self.config.password)
            .send()
            .await?;
        let status = resp.status().as_u16();
        let body = resp.text().await?;
        if !(200..300).contains(&status) {
            return Err(LavalinkError::Api { status, body });
        }
        Ok(serde_json::from_str(&body)?)
    }

    /// Update a guild player via `PATCH /v4/sessions/{session_id}/players/{guild_id}`.
    pub async fn update_player(
        &self,
        session_id: &str,
        guild_id: GuildId,
        update: &LavalinkPlayerUpdate,
    ) -> Result<Value, LavalinkError> {
        let url = format!(
            "{}/v4/sessions/{session_id}/players/{guild_id}",
            self.config.base_url.trim_end_matches('/')
        );
        let payload = serde_json::to_vec(update)?;
        let resp = self
            .http
            .patch(&url)
            .header("Authorization", &self.config.password)
            .header("Content-Type", "application/json")
            .body(payload)
            .send()
            .await?;
        let status = resp.status().as_u16();
        let body = resp.text().await?;
        if !(200..300).contains(&status) {
            return Err(LavalinkError::Api { status, body });
        }
        Ok(serde_json::from_str(&body)?)
    }

    /// Destroy a guild player via `DELETE /v4/sessions/{session_id}/players/{guild_id}`.
    pub async fn destroy_player(
        &self,
        session_id: &str,
        guild_id: GuildId,
    ) -> Result<(), LavalinkError> {
        let url = format!(
            "{}/v4/sessions/{session_id}/players/{guild_id}",
            self.config.base_url.trim_end_matches('/')
        );
        let resp = self
            .http
            .delete(&url)
            .header("Authorization", &self.config.password)
            .send()
            .await?;
        let status = resp.status().as_u16();
        if !(200..300).contains(&status) {
            let body = resp.text().await.unwrap_or_default();
            return Err(LavalinkError::Api { status, body });
        }
        Ok(())
    }

    /// Fetch node version and plugin capabilities via `GET /v4/info`.
    pub async fn get_info(&self) -> Result<Value, LavalinkError> {
        let url = format!("{}/v4/info", self.config.base_url.trim_end_matches('/'));
        let resp = self
            .http
            .get(&url)
            .header("Authorization", &self.config.password)
            .send()
            .await?;
        let status = resp.status().as_u16();
        let body = resp.text().await?;
        if !(200..300).contains(&status) {
            return Err(LavalinkError::Api { status, body });
        }
        Ok(serde_json::from_str(&body)?)
    }

    /// Connect to `GET /v4/websocket` and collect up to `max_events` typed [`LavalinkMessage`]s
    /// (or invoke `on_message` until the server closes or `on_message` returns `false`).
    pub async fn stream_events<F>(&self, mut on_message: F) -> Result<(), LavalinkError>
    where
        F: FnMut(LavalinkMessage) -> bool,
    {
        let ws_base = self
            .config
            .base_url
            .trim_end_matches('/')
            .replacen("https://", "wss://", 1)
            .replacen("http://", "ws://", 1);
        let ws_url = format!("{ws_base}/v4/websocket");
        let mut req = ws_url
            .into_client_request()
            .map_err(|e| LavalinkError::WebSocket(e.to_string()))?;
        let headers = req.headers_mut();
        headers.insert(
            "Authorization",
            HeaderValue::from_str(&self.config.password)
                .map_err(|e| LavalinkError::WebSocket(e.to_string()))?,
        );
        headers.insert(
            "User-Id",
            HeaderValue::from_str(&self.config.user_id.to_string())
                .map_err(|e| LavalinkError::WebSocket(e.to_string()))?,
        );
        headers.insert(
            "Client-Name",
            HeaderValue::from_str(&self.config.client_name)
                .map_err(|e| LavalinkError::WebSocket(e.to_string()))?,
        );
        if let Some(sid) = &self.config.resume_session_id {
            headers.insert(
                "Session-Id",
                HeaderValue::from_str(sid).map_err(|e| LavalinkError::WebSocket(e.to_string()))?,
            );
        }

        let (mut ws, _) = connect_async(req)
            .await
            .map_err(|e| LavalinkError::WebSocket(e.to_string()))?;

        while let Some(frame) = ws.next().await {
            let msg = frame.map_err(|e| LavalinkError::WebSocket(e.to_string()))?;
            if let WsMessage::Text(txt) = msg {
                let parsed: LavalinkMessage = serde_json::from_str(&txt)?;
                if !on_message(parsed) {
                    break;
                }
            } else if matches!(msg, WsMessage::Close(_)) {
                break;
            }
        }
        Ok(())
    }
}
