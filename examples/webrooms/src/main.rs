//! Authenticated multi-user WebSocket rooms (`v = 2`) with a registered bot
//! participant, isolated per-user private forms, resumable cursor replay,
//! optional SQLite WAL recovery, and optional live 3-voter cluster handoff.
//!
//! Runs on loopback without Telegram dependencies. Rooms own membership,
//! monotonic ordering, bounded history, and visits; private bot dialogs live on
//! a separate `(room_id, user_id)` key.

mod auth;
mod hub;
mod persistence;
mod protocol;
mod ws;

use std::env;
use std::error::Error;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::body::Bytes;
use axum::extract::ws::WebSocketUpgrade;
use axum::extract::{Path, Query, State};
use axum::http::header::{CONTENT_TYPE, SET_COOKIE};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::{delete, get, post};
use axum::serve;
use relega_room::group::GroupRefusal;
use serde::{Deserialize, Serialize};
use tokio::net::TcpListener;
use tokio::signal::ctrl_c;

use auth::{clear_cookie_header, session_cookie_header, valid_id, verify_origin};
use hub::{Config, RoomService, RoomTurnError};
use protocol::{CommittedEventsResponse, MAX_HTTP_BYTES, MAX_WS_BYTES, Scope};

type Failure = Box<dyn Error + Send + Sync>;

const HEALTH_PROBE_TIMEOUT: Duration = Duration::from_secs(1);

#[derive(Clone)]
struct AppState {
    service: Arc<RoomService>,
    port: u16,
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

#[derive(Serialize)]
struct ErrorBody<'a> {
    error: &'a str,
}

#[tokio::main(flavor = "multi_thread", worker_threads = 2)]
async fn main() -> Result<(), Failure> {
    let db_path = env::var_os("RELEGA_WEBROOMS_DB").map(PathBuf::from);
    let config = Config {
        db_path,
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
    Router::new()
        .route("/", get(index))
        .route("/healthz", get(healthz))
        .route("/auth/login", post(login))
        .route("/auth/logout", post(logout))
        .route("/auth/me", get(me))
        .route("/rooms", get(list_rooms).post(create_room))
        .route("/rooms/{room_id}/members", post(add_member))
        .route("/rooms/{room_id}/members/{member}", delete(revoke_member))
        .route("/rooms/{room_id}/events", get(room_events))
        .route("/ws/rooms/{room_id}", get(ws_room))
        .with_state(state)
}

async fn index() -> Html<&'static str> {
    Html(include_str!("../index.html"))
}

async fn healthz(State(state): State<AppState>) -> Response {
    let report = state.service.health(HEALTH_PROBE_TIMEOUT).await;
    let status =
        StatusCode::from_u16(report.http_status_code()).unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
    json_response(status, &report)
}

async fn login(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(code) = verify_origin(&headers, state.port) {
        return json_error(code, "foreign origin");
    }
    let req: LoginRequest = match parse_json(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let Some((user, token)) = state.service.auth().login(req.username.trim()) else {
        return json_error(StatusCode::UNAUTHORIZED, "unknown user");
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
    response
}

async fn logout(State(state): State<AppState>, headers: HeaderMap) -> Response {
    if let Err(code) = verify_origin(&headers, state.port) {
        return json_error(code, "foreign origin");
    }
    state.service.auth().logout(&headers);
    let mut response = StatusCode::NO_CONTENT.into_response();
    if let Ok(cookie) = HeaderValue::from_str(&clear_cookie_header()) {
        response.headers_mut().insert(SET_COOKIE, cookie);
    }
    response
}

async fn me(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match state.service.auth().authenticate(&headers) {
        Ok(user) => user,
        Err(code) => return json_error(code, "authentication required"),
    };
    json_response(
        StatusCode::OK,
        &MeResponse {
            user: user.to_string(),
            users: state.service.auth().users(),
        },
    )
}

async fn list_rooms(State(state): State<AppState>, headers: HeaderMap) -> Response {
    let user = match state.service.auth().authenticate(&headers) {
        Ok(user) => user,
        Err(code) => return json_error(code, "authentication required"),
    };
    let rooms = state.service.list_rooms_for(&user).await;
    json_response(StatusCode::OK, &rooms)
}

async fn create_room(State(state): State<AppState>, headers: HeaderMap, body: Bytes) -> Response {
    if let Err(code) = verify_origin(&headers, state.port) {
        return json_error(code, "foreign origin");
    }
    let user = match state.service.auth().authenticate(&headers) {
        Ok(user) => user,
        Err(code) => return json_error(code, "authentication required"),
    };
    let req: CreateRoomRequest = match parse_json(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let room_id = req.room_id.trim();
    if !valid_id(room_id) {
        return json_error(StatusCode::BAD_REQUEST, "invalid room_id");
    }
    match state.service.create_room(room_id, &user).await {
        Ok(summary) => json_response(StatusCode::CREATED, &summary),
        Err(RoomTurnError::Refusal(GroupRefusal::AlreadyMember)) => {
            json_error(StatusCode::CONFLICT, "room already exists")
        }
        Err(err) => map_room_error(&err),
    }
}

async fn add_member(
    State(state): State<AppState>,
    Path(room_id): Path<String>,
    headers: HeaderMap,
    body: Bytes,
) -> Response {
    if let Err(code) = verify_origin(&headers, state.port) {
        return json_error(code, "foreign origin");
    }
    let actor = match state.service.auth().authenticate(&headers) {
        Ok(user) => user,
        Err(code) => return json_error(code, "authentication required"),
    };
    let req: MemberRequest = match parse_json(&body) {
        Ok(req) => req,
        Err(resp) => return resp,
    };
    let member = req.user.trim();
    if !valid_id(member) || !state.service.auth().has_user(member) {
        return json_error(StatusCode::BAD_REQUEST, "unknown user");
    }
    match state.service.add_member(&room_id, &actor, member).await {
        Ok(_) => match state.service.room_summary(&Arc::from(room_id)).await {
            Ok(summary) => json_response(StatusCode::OK, &summary),
            Err(err) => map_room_error(&err),
        },
        Err(err) => map_room_error(&err),
    }
}

async fn revoke_member(
    State(state): State<AppState>,
    Path((room_id, member)): Path<(String, String)>,
    headers: HeaderMap,
) -> Response {
    if let Err(code) = verify_origin(&headers, state.port) {
        return json_error(code, "foreign origin");
    }
    let actor = match state.service.auth().authenticate(&headers) {
        Ok(user) => user,
        Err(code) => return json_error(code, "authentication required"),
    };
    match state.service.revoke_member(&room_id, &actor, &member).await {
        Ok(_) => match state.service.room_summary(&Arc::from(room_id)).await {
            Ok(summary) => json_response(StatusCode::OK, &summary),
            Err(err) => map_room_error(&err),
        },
        Err(err) => map_room_error(&err),
    }
}

/// Authenticated sequence fetch (`GET /rooms/{room_id}/events`) for disconnected browsers.
///
/// Requires active room membership and returns `403 Forbidden` after revocation.
async fn room_events(
    State(state): State<AppState>,
    Path(room_id): Path<String>,
    Query(query): Query<EventsQuery>,
    headers: HeaderMap,
) -> Response {
    let user = match state.service.auth().authenticate(&headers) {
        Ok(user) => user,
        Err(code) => return json_error(code, "authentication required"),
    };
    if !valid_id(&room_id) || !state.service.room_exists(&room_id) {
        return json_error(StatusCode::NOT_FOUND, "room not found");
    }
    let scope = query.scope.unwrap_or(Scope::Room);
    let from_seq = query.from_seq.unwrap_or(1);
    let room_key: Arc<str> = Arc::from(room_id.as_str());
    match state
        .service
        .committed_events_for(&room_key, &user, scope, from_seq)
        .await
    {
        Ok(events) => json_response(
            StatusCode::OK,
            &CommittedEventsResponse {
                room_id,
                scope,
                events,
            },
        ),
        Err(err) => map_room_error(&err),
    }
}

async fn ws_room(
    State(state): State<AppState>,
    Path(room_id): Path<String>,
    Query(query): Query<WsQuery>,
    headers: HeaderMap,
    ws: WebSocketUpgrade,
) -> Response {
    if state.service.is_draining() {
        return json_error(StatusCode::SERVICE_UNAVAILABLE, "server shutting down");
    }
    if let Err(code) = verify_origin(&headers, state.port) {
        return json_error(code, "foreign origin");
    }
    let user = match state.service.auth().authenticate(&headers) {
        Ok(user) => user,
        Err(code) => return json_error(code, "authentication required"),
    };
    if !valid_id(&room_id) || !state.service.room_exists(&room_id) {
        return json_error(StatusCode::NOT_FOUND, "room not found");
    }
    let room_key: Arc<str> = Arc::from(room_id);
    match state.service.check_member(&room_key, &user).await {
        Ok(true) => {}
        Ok(false) => return json_error(StatusCode::FORBIDDEN, "not a room member"),
        Err(err) => return map_room_error(&err),
    }
    let sub_id = query
        .sub
        .filter(|s| valid_id(s))
        .unwrap_or_else(|| format!("user-{user}"));
    let last_cursor = query.last_cursor;
    let service = Arc::clone(&state.service);
    ws.max_message_size(MAX_WS_BYTES)
        .max_frame_size(MAX_WS_BYTES)
        .on_upgrade(move |socket| {
            ws::handle_socket(socket, service, room_key, user, sub_id, last_cursor)
        })
}

fn parse_json<T: for<'de> Deserialize<'de>>(body: &Bytes) -> Result<T, Response> {
    if body.len() > MAX_HTTP_BYTES {
        return Err(json_error(
            StatusCode::PAYLOAD_TOO_LARGE,
            "request body too large",
        ));
    }
    serde_json::from_slice(body)
        .map_err(|_| json_error(StatusCode::BAD_REQUEST, "malformed JSON body"))
}

fn map_room_error(err: &RoomTurnError) -> Response {
    match err {
        RoomTurnError::NotFound => json_error(StatusCode::NOT_FOUND, "room not found"),
        RoomTurnError::Refusal(GroupRefusal::NotMember | GroupRefusal::NotOwner) => {
            json_error(StatusCode::FORBIDDEN, "forbidden")
        }
        RoomTurnError::Refusal(GroupRefusal::AlreadyMember) => {
            json_error(StatusCode::CONFLICT, "already a member")
        }
        RoomTurnError::Refusal(GroupRefusal::CannotRevokeOwner) => {
            json_error(StatusCode::BAD_REQUEST, "cannot revoke room owner")
        }
        RoomTurnError::Refusal(GroupRefusal::MemberAbsent) => {
            json_error(StatusCode::NOT_FOUND, "member not in room")
        }
        RoomTurnError::Refusal(_) => json_error(StatusCode::BAD_REQUEST, "room refused command"),
        RoomTurnError::Overloaded(_) | RoomTurnError::Stopped | RoomTurnError::Storage(_) => {
            json_error(StatusCode::SERVICE_UNAVAILABLE, "room unavailable")
        }
    }
}

fn json_response<T: Serialize>(status: StatusCode, payload: &T) -> Response {
    let body = serde_json::to_string(payload).unwrap_or_else(|_| String::from("{}"));
    (
        status,
        [(CONTENT_TYPE, HeaderValue::from_static("application/json"))],
        body,
    )
        .into_response()
}

fn json_error(status: StatusCode, message: &str) -> Response {
    json_response(status, &ErrorBody { error: message })
}

#[cfg(test)]
mod tests;
