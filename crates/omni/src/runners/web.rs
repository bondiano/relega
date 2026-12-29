//! Reusable Axum 0.8 WebSocket + HTTP JSON runner for [`OmniRuntime`].
//!
//! Exposes:
//! - `GET /` (optional embedded HTML chat UI)
//! - `GET /healthz` (`"ok"`)
//! - `GET /api/meta` (registered commands + active channels)
//! - `POST /web/{room_id}/{user_id}` (HTTP JSON dispatch)
//! - `GET /ws/{room_id}/{user_id}` (live bidirectional WebSocket with real-time pub/sub push
//!   whenever Telegram, Discord, or another Web tab updates the same linked [`OmniKey`])

use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::{Path, RawQuery, State};
use axum::response::{Html, IntoResponse};
use axum::routing::{get, post};
use axum::{Json, Router};
use relega_storage::KeyValueStore;
use serde_json::{Value, json};
use tokio::select;
use tokio::sync::broadcast;
use tracing::debug;

use crate::channel::{ChannelPeer, OmniKey};
use crate::event::OmniCommandSpec;
use crate::runtime::{OmniActor, OmniReply, OmniRuntime, OmniTurnUpdate, web_event_from_json};

/// Configuration for [`omni_web_router`].
#[derive(Clone, Debug, Default)]
pub struct OmniWebConfig {
    /// Optional HTML page served at `GET /`.
    pub index_html: Option<String>,
    /// Commands advertised at `GET /api/meta` and on WebSocket connect.
    pub commands: Vec<OmniCommandSpec>,
    /// Active channel labels shown in `/api/meta` (e.g. `["web", "telegram", "discord"]`).
    pub active_channels: Vec<String>,
}

impl OmniWebConfig {
    /// Create a Web router config with command metadata and default `["web"]` channel tag.
    #[must_use]
    pub fn new(commands: Vec<OmniCommandSpec>) -> Self {
        Self {
            index_html: None,
            commands,
            active_channels: vec![String::from("web")],
        }
    }

    /// Serve `html` at `GET /`.
    #[must_use]
    pub fn with_index_html(mut self, html: impl Into<String>) -> Self {
        self.index_html = Some(html.into());
        self
    }

    /// Advertise the set of active channels (e.g. `["web", "telegram"]`).
    #[must_use]
    pub fn with_active_channels(mut self, channels: Vec<String>) -> Self {
        self.active_channels = channels;
        self
    }
}

struct WebState<A, S> {
    runtime: Arc<OmniRuntime<A, S>>,
    bus: broadcast::Sender<OmniTurnUpdate>,
    config: OmniWebConfig,
}

fn parse_locale_query(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    for pair in raw.split('&') {
        if let Some((k, v)) = pair.split_once('=')
            && k == "locale"
        {
            let trimmed = v.trim();
            if !trimmed.is_empty() && trimmed.len() <= 16 {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

/// Build a reusable Axum [`Router`] serving WebSocket + HTTP JSON + optional HTML UI over `runtime`.
pub fn omni_web_router<A, S>(runtime: Arc<OmniRuntime<A, S>>, config: OmniWebConfig) -> Router
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
{
    let (bus, _) = broadcast::channel::<OmniTurnUpdate>(256);
    let tx = bus.clone();
    runtime.subscribe(move |update| {
        let _ = tx.send(update.clone());
    });

    let state = Arc::new(WebState {
        runtime,
        bus,
        config,
    });

    let mut router = Router::new()
        .route("/healthz", get(|| async { "ok" }))
        .route("/api/meta", get(handle_meta::<A, S>))
        .route("/web/{room_id}/{user_id}", post(handle_web_post::<A, S>))
        .route("/ws/{room_id}/{user_id}", get(handle_ws_upgrade::<A, S>));

    if state.config.index_html.is_some() {
        router = router.route("/", get(handle_index::<A, S>));
    }

    router.with_state(state)
}

async fn handle_index<A, S>(State(st): State<Arc<WebState<A, S>>>) -> impl IntoResponse
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
{
    Html(st.config.index_html.clone().unwrap_or_default())
}

async fn handle_meta<A, S>(State(st): State<Arc<WebState<A, S>>>) -> Json<Value>
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
{
    Json(json!({
        "channels": st.config.active_channels,
        "commands": commands_json(&st.config.commands),
    }))
}

async fn handle_web_post<A, S>(
    State(st): State<Arc<WebState<A, S>>>,
    Path((room_id, user_id)): Path<(String, String)>,
    Json(body): Json<Value>,
) -> Json<Value>
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
{
    let Some((peer, event, raw)) = web_event_from_json(&room_id, &user_id, &body) else {
        return Json(json!({ "ok": false, "error": "invalid web event payload" }));
    };
    match st.runtime.dispatch(peer, event, Some(raw)).await {
        Ok(res) => {
            let replies: Vec<Value> = res.replies.iter().map(OmniReply::to_web_json).collect();
            let linked = matches!(res.key, OmniKey::LinkedAccount(_));
            Json(json!({
                "ok": true,
                "key": res.key.to_string(),
                "linked": linked,
                "state": res.state,
                "replies": replies,
            }))
        }
        Err(err) => Json(json!({ "ok": false, "error": err.to_string() })),
    }
}

async fn handle_ws_upgrade<A, S>(
    ws: WebSocketUpgrade,
    State(st): State<Arc<WebState<A, S>>>,
    Path((room_id, user_id)): Path<(String, String)>,
    RawQuery(query): RawQuery,
) -> impl IntoResponse
where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
{
    let locale = parse_locale_query(query.as_deref());
    ws.on_upgrade(move |socket| run_ws_session(socket, st, room_id, user_id, locale))
}

#[expect(
    clippy::too_many_lines,
    reason = "bidirectional WebSocket loop handling inbound client frames and broadcast sync updates"
)]
async fn run_ws_session<A, S>(
    mut socket: WebSocket,
    st: Arc<WebState<A, S>>,
    room_id: String,
    user_id: String,
    default_locale: Option<String>,
) where
    A: OmniActor + 'static,
    S: KeyValueStore + Clone + 'static,
{
    let mut rx = st.bus.subscribe();
    let mut base_peer = ChannelPeer::web(&room_id, &user_id);
    base_peer.locale = default_locale.clone();

    let Ok(mut current_key) = st.runtime.resolve_key(&base_peer).await else {
        return;
    };
    let mut last_own_turn_id: u64 = 0;
    let initial_state = st
        .runtime
        .load_state(&current_key)
        .await
        .ok()
        .and_then(|s| serde_json::to_value(s).ok())
        .unwrap_or(Value::Null);

    let hello = json!({
        "type": "connected",
        "room_id": room_id,
        "user_id": user_id,
        "key": current_key.to_string(),
        "linked": matches!(current_key, OmniKey::LinkedAccount(_)),
        "state": initial_state,
        "channels": st.config.active_channels,
        "commands": commands_json(&st.config.commands),
    });
    if socket
        .send(Message::Text(hello.to_string().into()))
        .await
        .is_err()
    {
        return;
    }

    loop {
        select! {
            inbound = socket.recv() => {
                let Some(Ok(frame)) = inbound else {
                    break;
                };
                match frame {
                    Message::Text(raw_text) => {
                        let Ok(mut payload) = serde_json::from_str::<Value>(&raw_text) else {
                            continue;
                        };
                        if payload.get("type").and_then(Value::as_str) == Some("ping") {
                            let _ = socket.send(Message::Text(json!({ "type": "pong" }).to_string().into())).await;
                            continue;
                        }
                        if payload.get("locale").is_none()
                            && let Some(loc) = &default_locale
                            && let Some(obj) = payload.as_object_mut()
                        {
                            obj.insert(String::from("locale"), Value::String(loc.clone()));
                        }
                        let Some((peer, event, raw)) = web_event_from_json(&room_id, &user_id, &payload) else {
                            let err = json!({ "type": "error", "error": "invalid web event payload" });
                            if socket.send(Message::Text(err.to_string().into())).await.is_err() {
                                break;
                            }
                            continue;
                        };
                        match st.runtime.dispatch(peer, event, Some(raw)).await {
                            Ok(res) => {
                                current_key = res.key.clone();
                                last_own_turn_id = res.turn_id;
                                let replies: Vec<Value> = res.replies.iter().map(OmniReply::to_web_json).collect();
                                let frame = json!({
                                    "type": "turn",
                                    "source": "web",
                                    "key": res.key.to_string(),
                                    "linked": matches!(res.key, OmniKey::LinkedAccount(_)),
                                    "state": res.state,
                                    "replies": replies,
                                });
                                if socket.send(Message::Text(frame.to_string().into())).await.is_err() {
                                    break;
                                }
                            }
                            Err(err) => {
                                let frame = json!({ "type": "error", "error": err.to_string() });
                                if socket.send(Message::Text(frame.to_string().into())).await.is_err() {
                                    break;
                                }
                            }
                        }
                    }
                    Message::Ping(data) => {
                        if socket.send(Message::Pong(data)).await.is_err() {
                            break;
                        }
                    }
                    Message::Close(_) => break,
                    Message::Pong(_) | Message::Binary(_) => {}
                }
            }
            published = rx.recv() => {
                match published {
                    Ok(update) => {
                        // Refresh resolved key in case another channel just completed /link for this user.
                        if let Ok(resolved) = st.runtime.resolve_key(&base_peer).await {
                            current_key = resolved;
                        }
                        if update.key == current_key && update.turn_id != last_own_turn_id {
                            let replies: Vec<Value> = update.replies.iter().map(OmniReply::to_web_json).collect();
                            let frame = json!({
                                "type": "sync",
                                "source": update.source_channel.as_str(),
                                "key": update.key.to_string(),
                                "linked": matches!(update.key, OmniKey::LinkedAccount(_)),
                                "state": update.state_json,
                                "replies": replies,
                            });
                            if socket.send(Message::Text(frame.to_string().into())).await.is_err() {
                                break;
                            }
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        debug!(skipped, "omni web ws subscriber lagged");
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

fn commands_json(commands: &[OmniCommandSpec]) -> Vec<Value> {
    commands
        .iter()
        .map(|spec| {
            json!({
                "name": spec.name,
                "description": spec.description,
                "usage": spec.usage(),
            })
        })
        .collect()
}
