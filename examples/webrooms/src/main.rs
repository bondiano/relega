//! Authenticated multi-user WebSocket rooms (`v = 2`) with pluggable bot
//! participants (`room-bot`, `timer-bot`), isolated private forms with inactivity
//! auto-timeout, ephemeral typing signals (`SignalQueue`), resumable two-phase
//! cursor replay, optional SQLite WAL recovery, live 3-voter mTLS cluster handoff,
//! and a built-in `/debug/actors` live inspector — with zero Telegram dependencies.

mod auth;
mod bots;
mod presence;
mod protocol;
mod service;

use std::env;
use std::error::Error;
use std::future::ready;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{FromRequestParts, Path, Query, State};
use axum::http::header::SET_COOKIE;
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::serve;
use relega_axum::ws::{
    WsConfig, WsOut, health_router, inspector_router, json_response, serve_topic_ws,
    verify_localhost_origin,
};
use relega_room::group::GroupRefusal;
use relega_tokio::CloseReason;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::signal::ctrl_c;

use auth::{clear_cookie_header, session_cookie_header, valid_id};
use protocol::{
    ClientFrame, CommittedEventsResponse, MAX_HTTP_BYTES, MAX_WS_BYTES, PROTOCOL_VERSION, Scope,
    ServerFrame,
};
use service::{Config, RoomService, RoomTurnError};

type Failure = Box<dyn Error + Send + Sync>;

const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone)]
struct AppState {
    service: Arc<RoomService>,
    port: u16,
}

/// Axum extractor authenticating `Authorization: Bearer` or `HttpOnly` session cookies.
struct AuthUser(Arc<str>);

impl FromRequestParts<AppState> for AuthUser {
    type Rejection = ApiError;

    fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        ready(
            state
                .service
                .auth()
                .authenticate(&parts.headers)
                .map(Self)
                .map_err(|code| ApiError::new(code, "authentication required")),
        )
    }
}

/// Axum extractor rejecting cross-site browser requests on loopback.
struct SameOrigin;

impl FromRequestParts<AppState> for SameOrigin {
    type Rejection = ApiError;

    fn from_request_parts(
        parts: &mut Parts,
        state: &AppState,
    ) -> impl Future<Output = Result<Self, Self::Rejection>> + Send {
        ready(
            verify_localhost_origin(&parts.headers, state.port)
                .map(|()| Self)
                .map_err(|code| ApiError::new(code, "foreign origin")),
        )
    }
}

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
}

struct ApiError {
    status: StatusCode,
    message: &'static str,
}

impl ApiError {
    const fn new(status: StatusCode, message: &'static str) -> Self {
        Self { status, message }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        json_response(
            self.status,
            &ErrorBody {
                error: self.message,
            },
        )
    }
}

impl From<RoomTurnError> for ApiError {
    fn from(err: RoomTurnError) -> Self {
        match err {
            RoomTurnError::NotFound => Self::new(StatusCode::NOT_FOUND, "room not found"),
            RoomTurnError::Refusal(GroupRefusal::NotMember | GroupRefusal::NotOwner) => {
                Self::new(StatusCode::FORBIDDEN, "forbidden")
            }
            RoomTurnError::Refusal(GroupRefusal::AlreadyMember) => {
                Self::new(StatusCode::CONFLICT, "already a member")
            }
            RoomTurnError::Refusal(GroupRefusal::CannotRevokeOwner) => {
                Self::new(StatusCode::BAD_REQUEST, "cannot revoke room owner")
            }
            RoomTurnError::Refusal(GroupRefusal::MemberAbsent) => {
                Self::new(StatusCode::NOT_FOUND, "member not in room")
            }
            RoomTurnError::Refusal(_) => Self::new(StatusCode::BAD_REQUEST, "room refused command"),
            RoomTurnError::Storage(_) => {
                Self::new(StatusCode::SERVICE_UNAVAILABLE, "room unavailable")
            }
        }
    }
}

#[derive(Deserialize)]
struct LoginRequest {
    username: String,
}

#[derive(Serialize)]
struct LoginResponse {
    user: String,
    token: String,
    users: Vec<String>,
}

#[derive(Serialize)]
struct MeResponse {
    user: String,
    users: Vec<String>,
}

#[derive(Deserialize)]
struct CreateRoomRequest {
    room_id: String,
}

#[derive(Deserialize)]
struct MemberRequest {
    user: String,
}

#[derive(Deserialize)]
struct WsQuery {
    #[serde(default)]
    last_cursor: Option<u64>,
    #[serde(default)]
    sub: Option<String>,
}

#[derive(Deserialize)]
struct EventsQuery {
    #[serde(default)]
    from_seq: Option<u64>,
    #[serde(default)]
    scope: Option<Scope>,
}

#[derive(Deserialize)]
struct CompactRoomRequest {
    retain_from_pos: u64,
}

#[derive(Serialize)]
struct PresenceStatsResponse {
    coalesced: u64,
    dropped: u64,
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<(), Failure> {
    let config = Config {
        db_path: env::var_os("RELEGA_WEBROOMS_DB").map(PathBuf::from),
        ..Config::default()
    };
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 3001)).await?;
    println!("Open http://{}/ in your browser", listener.local_addr()?);
    run(listener, config, async {
        let _ = ctrl_c().await;
    })
    .await
}

async fn run(
    listener: TcpListener,
    config: Config,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Failure> {
    let service = RoomService::start(config).await?;
    run_with_service(listener, service, stop).await
}

async fn run_with_service(
    listener: TcpListener,
    service: Arc<RoomService>,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Failure> {
    let port = listener.local_addr()?.port();
    let app = router(AppState {
        service: Arc::clone(&service),
        port,
    });

    let serve_result = serve(listener, app).with_graceful_shutdown(stop).await;
    let drained = service.shutdown().await;
    serve_result?;
    if !drained {
        return Err("rooms server did not drain cleanly before shutdown deadline".into());
    }
    Ok(())
}

fn router(state: AppState) -> Router {
    let system = state.service.system().clone();
    Router::new()
        .route("/", get(|| async { Html(include_str!("../index.html")) }))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/rooms", get(list_rooms).post(create_room))
        .route("/rooms/{room_id}/members", post(add_member))
        .route("/rooms/{room_id}/members/{member}", delete(revoke_member))
        .route("/rooms/{room_id}/events", get(room_events))
        .route("/rooms/{room_id}/compact", post(compact_room))
        .route("/rooms/{room_id}/presence", get(room_presence))
        .route("/ws/rooms/{room_id}", get(ws_room))
        .with_state(state)
        .merge(health_router(system.clone(), HEALTH_PROBE_TIMEOUT))
        .merge(inspector_router(system, 16))
}

async fn login(
    State(state): State<AppState>,
    _origin: SameOrigin,
    body: Bytes,
) -> Result<Response, ApiError> {
    let req: LoginRequest = parse_json(&body)?;
    let Some((user, token)) = state.service.auth().login(req.username.trim()) else {
        return Err(ApiError::new(StatusCode::UNAUTHORIZED, "unknown user"));
    };
    let payload = LoginResponse {
        user: user.to_string(),
        token: token.as_str().to_owned(),
        users: state.service.auth().users(),
    };
    let mut response = json_response(StatusCode::OK, &payload);
    if let Ok(cookie) = HeaderValue::from_str(&session_cookie_header(&token)) {
        response.headers_mut().insert(SET_COOKIE, cookie);
    }
    Ok(response)
}

async fn logout(
    State(state): State<AppState>,
    _origin: SameOrigin,
    headers: HeaderMap,
) -> Response {
    state.service.auth().logout(&headers);
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Ok(cookie) = HeaderValue::from_str(&clear_cookie_header()) {
        response.headers_mut().insert(SET_COOKIE, cookie);
    }
    response
}

async fn me(State(state): State<AppState>, AuthUser(user): AuthUser) -> Response {
    json_response(
        StatusCode::OK,
        &MeResponse {
            user: user.to_string(),
            users: state.service.auth().users(),
        },
    )
}

async fn list_rooms(State(state): State<AppState>, AuthUser(user): AuthUser) -> Response {
    let rooms = state.service.list_rooms_for(&user).await;
    json_response(StatusCode::OK, &rooms)
}

async fn create_room(
    State(state): State<AppState>,
    _origin: SameOrigin,
    AuthUser(user): AuthUser,
    body: Bytes,
) -> Result<Response, ApiError> {
    let req: CreateRoomRequest = parse_json(&body)?;
    let room_id = req.room_id.trim();
    if !valid_id(room_id) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "invalid room_id"));
    }
    match state.service.create_room(room_id, &user).await {
        Ok(summary) => Ok(json_response(StatusCode::CREATED, &summary)),
        Err(RoomTurnError::Refusal(GroupRefusal::AlreadyMember)) => {
            Err(ApiError::new(StatusCode::CONFLICT, "room already exists"))
        }
        Err(err) => Err(err.into()),
    }
}

async fn add_member(
    State(state): State<AppState>,
    Path(room_id): Path<String>,
    _origin: SameOrigin,
    AuthUser(actor): AuthUser,
    body: Bytes,
) -> Result<Response, ApiError> {
    let req: MemberRequest = parse_json(&body)?;
    let member = req.user.trim();
    if !valid_id(member) || !state.service.auth().has_user(member) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "unknown user"));
    }
    let _ = state.service.add_member(&room_id, &actor, member).await?;
    let summary = state.service.room_summary(&room_id).await?;
    Ok(json_response(StatusCode::OK, &summary))
}

async fn revoke_member(
    State(state): State<AppState>,
    Path((room_id, member)): Path<(String, String)>,
    _origin: SameOrigin,
    AuthUser(actor): AuthUser,
) -> Result<Response, ApiError> {
    let _ = state
        .service
        .revoke_member(&room_id, &actor, &member)
        .await?;
    let summary = state.service.room_summary(&room_id).await?;
    Ok(json_response(StatusCode::OK, &summary))
}

async fn compact_room(
    State(state): State<AppState>,
    Path(room_id): Path<String>,
    _origin: SameOrigin,
    AuthUser(actor): AuthUser,
    body: Bytes,
) -> Result<Response, ApiError> {
    if !valid_id(&room_id) {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "room not found"));
    }
    let summary = state.service.room_summary(&room_id).await?;
    if summary.owner != actor.as_ref() {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden"));
    }
    let req: CompactRoomRequest = parse_json(&body)?;
    state
        .service
        .compact_room_stream(&room_id, req.retain_from_pos)
        .await?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn room_presence(
    State(state): State<AppState>,
    Path(room_id): Path<String>,
    AuthUser(user): AuthUser,
) -> Result<Response, ApiError> {
    if !valid_id(&room_id) || !state.service.check_member(&room_id, &user).await? {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "forbidden"));
    }
    let (coalesced, dropped) = state.service.presence_stats(&room_id).await?;
    Ok(json_response(
        StatusCode::OK,
        &PresenceStatsResponse { coalesced, dropped },
    ))
}

async fn room_events(
    State(state): State<AppState>,
    Path(room_id): Path<String>,
    Query(query): Query<EventsQuery>,
    AuthUser(user): AuthUser,
) -> Result<Response, ApiError> {
    if !valid_id(&room_id) || !state.service.room_exists(&room_id).await {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "room not found"));
    }
    let scope = query.scope.unwrap_or(Scope::Room);
    let from_seq = query.from_seq.unwrap_or(1);
    let events = state
        .service
        .committed_events_for(&room_id, &user, scope, from_seq)
        .await?;
    Ok(json_response(
        StatusCode::OK,
        &CommittedEventsResponse {
            room_id,
            scope,
            events,
        },
    ))
}

async fn ws_room(
    State(state): State<AppState>,
    Path(room_id): Path<String>,
    Query(query): Query<WsQuery>,
    _origin: SameOrigin,
    AuthUser(user): AuthUser,
    ws: WebSocketUpgrade,
) -> Result<Response, ApiError> {
    if state.service.system().is_draining() {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "server shutting down",
        ));
    }
    if !valid_id(&room_id) || !state.service.room_exists(&room_id).await {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "room not found"));
    }
    if !state.service.check_member(&room_id, &user).await? {
        return Err(ApiError::new(StatusCode::FORBIDDEN, "not a room member"));
    }

    let room_key: Arc<str> = Arc::from(room_id);
    let sub_id = query
        .sub
        .filter(|s| valid_id(s))
        .unwrap_or_else(|| format!("user-{user}"));
    let last_cursor = query.last_cursor;
    let service = Arc::clone(&state.service);
    let ws_cfg = WsConfig {
        outgoing_queue_capacity: service.config().outgoing_queue_capacity,
        write_timeout: service.config().write_timeout,
        ..WsConfig::default()
    };

    Ok(ws
        .max_message_size(MAX_WS_BYTES)
        .max_frame_size(MAX_WS_BYTES)
        .on_upgrade(move |socket| async move {
            let hub = service.hub().clone();
            let system = service.system().clone();
            let attach_svc = Arc::clone(&service);
            let attach_room = Arc::clone(&room_key);
            let attach_user = Arc::clone(&user);
            let attach_sub = sub_id.clone();

            serve_topic_ws(
                socket,
                hub,
                system,
                Arc::clone(&room_key),
                Arc::clone(&user),
                ws_cfg,
                move |subscriber| async move {
                    attach_svc
                        .attach_ws_subscriber(
                            &attach_room,
                            &attach_user,
                            &attach_sub,
                            last_cursor,
                            subscriber,
                        )
                        .await
                },
                ServerFrame::stream_cursor,
                move |raw, out| {
                    let svc = Arc::clone(&service);
                    let r = Arc::clone(&room_key);
                    let u = Arc::clone(&user);
                    let s = sub_id.clone();
                    async move { handle_client_frame(&svc, &r, &u, &s, &raw, &out).await }
                },
            )
            .await;
        }))
}

async fn handle_client_frame(
    service: &RoomService,
    room_id: &Arc<str>,
    user: &Arc<str>,
    sub_id: &str,
    raw: &str,
    out: &WsOut<ServerFrame>,
) -> bool {
    let parsed: ClientFrame = match serde_json::from_str(raw) {
        Ok(frame) => frame,
        Err(_) => {
            return out.enqueue_or_kick(ServerFrame::error(
                "bad_json",
                "expected versioned JSON frame",
            ));
        }
    };
    match parsed {
        ClientFrame::AckCursor { v, ack_cursor } => {
            if v != PROTOCOL_VERSION {
                return out.enqueue_or_kick(ServerFrame::error(
                    "unsupported_version",
                    "only protocol v=2 is supported",
                ));
            }
            if let Err(err) = service.ack_cursor(sub_id, room_id, ack_cursor).await {
                return out.enqueue_or_kick(ServerFrame::error("ack_failed", err.to_string()));
            }
            true
        }
        ClientFrame::Signal { v, kind } => {
            if v != PROTOCOL_VERSION {
                return out.enqueue_or_kick(ServerFrame::error(
                    "unsupported_version",
                    "only protocol v=2 is supported",
                ));
            }
            service.send_signal(room_id, user, kind);
            true
        }
        ClientFrame::Command {
            v,
            scope,
            command_id,
            text,
        } => {
            if v != PROTOCOL_VERSION {
                return out.enqueue_or_kick(ServerFrame::error(
                    "unsupported_version",
                    "only protocol v=2 is supported",
                ));
            }
            if text.trim().is_empty() {
                return out.enqueue_or_kick(ServerFrame::error(
                    "empty_message",
                    "message text cannot be empty",
                ));
            }
            let result = match scope {
                Scope::Room => {
                    service
                        .send_room_message(room_id, user, command_id.clone(), text)
                        .await
                }
                Scope::Private => {
                    service
                        .send_private_message(room_id, user, command_id.clone(), text)
                        .await
                }
            };
            match result {
                Ok(Some(receipt)) => {
                    if let Some(cid) = command_id {
                        out.enqueue_or_kick(ServerFrame::receipt(
                            room_id,
                            scope,
                            cid,
                            receipt.status,
                            receipt.seq,
                            receipt.reply,
                            receipt.detail,
                        ))
                    } else {
                        true
                    }
                }
                Ok(None) => true,
                Err(RoomTurnError::Refusal(GroupRefusal::NotMember)) => {
                    out.close(CloseReason::Revoked);
                    false
                }
                Err(RoomTurnError::Refusal(refusal)) => {
                    out.enqueue_or_kick(ServerFrame::error("refused", format!("{refusal:?}")))
                }
                Err(RoomTurnError::Storage(msg)) => {
                    out.enqueue_or_kick(ServerFrame::error("storage", msg))
                }
                Err(RoomTurnError::NotFound) => {
                    out.close(CloseReason::Shutdown);
                    false
                }
            }
        }
    }
}

fn parse_json<T: for<'de> Deserialize<'de>>(body: &Bytes) -> Result<T, ApiError> {
    if body.len() > MAX_HTTP_BYTES {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body too large",
        ));
    }
    serde_json::from_slice(body)
        .map_err(|_| ApiError::new(StatusCode::BAD_REQUEST, "malformed JSON body"))
}

#[cfg(test)]
mod tests;
