//! Reusable Axum 0.8 WebSocket realtime driver, two-phase replay-before-live
//! delivery, loopback origin verification, and [`ActorSystem`] health/inspector routes.
//!
//! Available under `feature = "ws"` with **zero** Telegram dependencies when
//! `default-features = false`.

use std::future::Future;
use std::hash::Hash;
use std::mem;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::ws::{CloseFrame, Message, WebSocket};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use http::{HeaderMap, HeaderValue, StatusCode, header};
use relega_tokio::{ActorSystem, CloseReason, TopicHub, TopicSubscriber};
use serde::Serialize;
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;

/// Configuration governing bounded outgoing queues, write timeouts, and close flushes.
#[derive(Clone, Copy, Debug)]
pub struct WsConfig {
    /// Capacity of the bounded live outgoing channel per WebSocket connection.
    pub outgoing_queue_capacity: usize,
    /// Maximum duration allowed for writing a single outgoing WebSocket frame before
    /// evicting the peer with [`CloseReason::SlowConsumer`] (`4008`).
    pub write_timeout: Duration,
    /// Maximum time allowed to flush a terminal WebSocket `CloseFrame`.
    pub close_flush_timeout: Duration,
}

impl Default for WsConfig {
    fn default() -> Self {
        Self {
            outgoing_queue_capacity: 32,
            write_timeout: Duration::from_secs(5),
            close_flush_timeout: Duration::from_millis(250),
        }
    }
}

/// Outgoing handle given to incoming text-frame callbacks to enqueue replies or trigger close.
pub struct WsOut<Frame> {
    tx: mpsc::Sender<Frame>,
    close_tx: watch::Sender<Option<CloseReason>>,
}

impl<Frame> Clone for WsOut<Frame> {
    fn clone(&self) -> Self {
        Self {
            tx: self.tx.clone(),
            close_tx: self.close_tx.clone(),
        }
    }
}

impl<Frame> WsOut<Frame> {
    /// Enqueue `frame` without blocking; kicks the socket with [`CloseReason::SlowConsumer`]
    /// and returns `false` if its bounded queue is full or closed.
    pub fn enqueue_or_kick(&self, frame: Frame) -> bool {
        match self.tx.try_send(frame) {
            Ok(()) => true,
            Err(mpsc::error::TrySendError::Full(_)) => {
                self.close_tx.send_replace(Some(CloseReason::SlowConsumer));
                false
            }
            Err(mpsc::error::TrySendError::Closed(_)) => false,
        }
    }

    /// Signal the writer task to send `CloseFrame(reason)` and terminate this connection.
    pub fn close(&self, reason: CloseReason) {
        self.close_tx.send_replace(Some(reason));
    }
}

/// Initial frames flushed directly to the socket **before** entering the bounded live loop.
///
/// Sending missed replay frames directly in Phase 1 prevents large catch-up batches from
/// overflowing `WsConfig::outgoing_queue_capacity`, while `dedup_cursor` lets Phase 2 skip
/// any live frame whose cursor was already covered during replay.
pub struct InitialFrames<Frame> {
    /// Ordered initial snapshot and replayed events flushed strictly before live frames.
    pub frames: Vec<Frame>,
    /// Highest stream cursor already included in `frames`, if any.
    pub dedup_cursor: Option<u64>,
}

/// Verify that a browser `Origin` header (when present) matches loopback on `port`.
///
/// Rejects cross-site browser requests with `403 Forbidden` before WebSocket upgrades or
/// state-mutating HTTP calls.
pub fn verify_localhost_origin(headers: &HeaderMap, port: u16) -> Result<(), StatusCode> {
    if let Some(origin) = headers.get(header::ORIGIN)
        && origin != format!("http://127.0.0.1:{port}").as_str()
        && origin != format!("http://localhost:{port}").as_str()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    Ok(())
}

/// Build an [`axum::Router`] serving `GET /healthz` backed by [`ActorSystem::health`].
pub fn health_router(system: ActorSystem, probe_timeout: Duration) -> Router {
    Router::new().route(
        "/healthz",
        get(move || {
            let sys = system.clone();
            async move {
                let report = sys.health(probe_timeout).await;
                let status = StatusCode::from_u16(report.http_status_code())
                    .unwrap_or(StatusCode::SERVICE_UNAVAILABLE);
                json_response(status, &report)
            }
        }),
    )
}

/// Build an [`axum::Router`] serving `GET /debug/actors` backed by [`ActorSystem::inspector_snapshot`].
pub fn inspector_router(system: ActorSystem, top_limit: usize) -> Router {
    Router::new().route(
        "/debug/actors",
        get(move || {
            let sys = system.clone();
            async move {
                let snap = sys.inspector_snapshot(top_limit);
                json_response(StatusCode::OK, &snap)
            }
        }),
    )
}

/// Serialize `payload` into a JSON [`Response`] with `status`.
pub fn json_response<T: Serialize>(status: StatusCode, payload: &T) -> Response {
    let body = serde_json::to_string(payload).unwrap_or_else(|_| String::from("{}"));
    (
        status,
        [(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        )],
        body,
    )
        .into_response()
}

struct RemoveOnDrop<Topic: Eq + Hash, User, Frame> {
    hub: TopicHub<Topic, User, Frame>,
    topic: Topic,
    conn_id: u64,
}

impl<Topic: Eq + Hash, User, Frame> Drop for RemoveOnDrop<Topic, User, Frame> {
    fn drop(&mut self) {
        self.hub.remove(&self.topic, self.conn_id);
    }
}

struct WriterContext<Topic, User, Frame, FCursor> {
    ws_tx: SplitSink<WebSocket, Message>,
    initial: InitialFrames<Frame>,
    cursor_of: FCursor,
    out_rx: mpsc::Receiver<Frame>,
    close_rx: watch::Receiver<Option<CloseReason>>,
    close_tx: watch::Sender<Option<CloseReason>>,
    shutdown_rx: watch::Receiver<bool>,
    hub: TopicHub<Topic, User, Frame>,
    topic: Topic,
    conn_id: u64,
    write_timeout: Duration,
    close_flush_timeout: Duration,
}

/// Drive a single authenticated WebSocket connection attached to a [`TopicHub`].
///
/// Lifecycle:
/// 1. Allocates `conn_id`, bounded live channel, and `TopicSubscriber`, then invokes
///    `attach(subscriber)` which atomically authorizes membership, computes replay frames,
///    and inserts `subscriber` into `hub` (typically inside the owning actor turn).
/// 2. Spawns a bounded writer task that flushes `InitialFrames` (Phase 1: snapshot + all
///    missed replay events, never overflowing the live queue) before switching to live
///    frames (Phase 2) with cursor deduplication.
/// 3. Dispatches incoming UTF-8 text frames to `on_text`, ignores `Ping`/`Pong`, terminates
///    on `Binary`/`Close`/`CloseReason`/`shutdown`, and removes the subscriber on drop.
#[expect(
    clippy::too_many_arguments,
    reason = "transport driver accepts explicit hub, system, config, attach, cursor extractor, and text handler"
)]
pub async fn serve_topic_ws<Topic, User, Frame, FAttach, AttachFut, FCursor, FText, TextFut>(
    socket: WebSocket,
    hub: TopicHub<Topic, User, Frame>,
    system: ActorSystem,
    topic: Topic,
    user: User,
    config: WsConfig,
    attach: FAttach,
    cursor_of: FCursor,
    on_text: FText,
) where
    Topic: Clone + Eq + Hash + Send + Sync + 'static,
    User: Clone + Send + Sync + 'static,
    Frame: Serialize + Send + Sync + 'static,
    FAttach: FnOnce(TopicSubscriber<User, Frame>) -> AttachFut,
    AttachFut: Future<Output = Result<InitialFrames<Frame>, CloseReason>>,
    FCursor: Fn(&Frame) -> Option<u64> + Send + 'static,
    FText: Fn(String, WsOut<Frame>) -> TextFut + Send + Sync + 'static,
    TextFut: Future<Output = bool> + Send,
{
    let (mut ws_tx, mut ws_rx) = socket.split();
    let conn_id = hub.next_conn_id();
    let (out_tx, out_rx) = mpsc::channel(config.outgoing_queue_capacity);
    let (close_tx, close_rx) = watch::channel(None::<CloseReason>);
    let mut shutdown_rx = system.subscribe_shutdown();

    let subscriber = TopicSubscriber {
        conn_id,
        user,
        tx: out_tx.clone(),
        close_tx: close_tx.clone(),
    };

    let initial = match attach(subscriber).await {
        Ok(initial) => initial,
        Err(reason) => {
            send_close_frame(&mut ws_tx, reason, config.close_flush_timeout).await;
            return;
        }
    };

    // Guaranteed hub removal on every exit path (normal close, revoke, slow consumer, panic).
    let _guard = RemoveOnDrop {
        hub: hub.clone(),
        topic: topic.clone(),
        conn_id,
    };

    let mut writer = tokio::spawn(run_writer(WriterContext {
        ws_tx,
        initial,
        cursor_of,
        out_rx,
        close_rx,
        close_tx: close_tx.clone(),
        shutdown_rx: shutdown_rx.clone(),
        hub,
        topic,
        conn_id,
        write_timeout: config.write_timeout,
        close_flush_timeout: config.close_flush_timeout,
    }));

    let ws_out = WsOut {
        tx: out_tx.clone(),
        close_tx: close_tx.clone(),
    };
    let on_text = Arc::new(on_text);

    let mut writer_done = false;
    let mut reader_close_rx = close_tx.subscribe();
    loop {
        if reader_close_rx.borrow().is_some() || *shutdown_rx.borrow() {
            break;
        }
        let next = tokio::select! {
            biased;
            _ = &mut writer => {
                writer_done = true;
                break;
            }
            _ = reader_close_rx.changed() => {
                if reader_close_rx.borrow().is_some() {
                    break;
                }
                continue;
            }
            _ = shutdown_rx.changed() => {
                if *shutdown_rx.borrow() {
                    break;
                }
                continue;
            }
            msg = ws_rx.next() => msg,
        };

        let Some(Ok(frame)) = next else {
            break;
        };
        let text = match frame {
            Message::Text(text) => text.to_string(),
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Binary(_) | Message::Close(_) => break,
        };
        if !on_text(text, ws_out.clone()).await {
            break;
        }
    }

    drop(ws_out);
    drop(out_tx);
    if !writer_done {
        let _ = timeout(config.close_flush_timeout * 2, &mut writer).await;
        writer.abort();
    }
}

async fn run_writer<Topic, User, Frame, FCursor>(
    mut ctx: WriterContext<Topic, User, Frame, FCursor>,
) where
    Topic: Eq + Hash,
    Frame: Serialize,
    FCursor: Fn(&Frame) -> Option<u64>,
{
    // Phase 1: Flush snapshot + all missed replay frames strictly before live frames.
    let initial_frames = mem::take(&mut ctx.initial.frames);
    let dedup_cursor = ctx.initial.dedup_cursor;
    for frame in &initial_frames {
        if !write_or_evict(&mut ctx, frame).await {
            return;
        }
    }

    // Phase 2: Stream live frames from bounded channel, deduplicating any overlap with Phase 1.
    loop {
        let close_reason = *ctx.close_rx.borrow();
        if let Some(reason) = close_reason {
            send_close_frame(&mut ctx.ws_tx, reason, ctx.close_flush_timeout).await;
            return;
        }
        if *ctx.shutdown_rx.borrow() {
            send_close_frame(
                &mut ctx.ws_tx,
                CloseReason::Shutdown,
                ctx.close_flush_timeout,
            )
            .await;
            return;
        }
        tokio::select! {
            biased;
            _ = ctx.close_rx.changed() => {
                let close_reason = *ctx.close_rx.borrow();
                if let Some(reason) = close_reason {
                    send_close_frame(&mut ctx.ws_tx, reason, ctx.close_flush_timeout).await;
                    return;
                }
            }
            _ = ctx.shutdown_rx.changed() => {
                if *ctx.shutdown_rx.borrow() {
                    send_close_frame(&mut ctx.ws_tx, CloseReason::Shutdown, ctx.close_flush_timeout).await;
                    return;
                }
            }
            maybe_frame = ctx.out_rx.recv() => {
                let Some(frame) = maybe_frame else {
                    return;
                };
                if let (Some(floor), Some(cur)) = (dedup_cursor, (ctx.cursor_of)(&frame))
                    && cur <= floor
                {
                    continue;
                }
                if !write_or_evict(&mut ctx, &frame).await {
                    return;
                }
            }
        }
    }
}

async fn write_or_evict<Topic, User, Frame, FCursor>(
    ctx: &mut WriterContext<Topic, User, Frame, FCursor>,
    frame: &Frame,
) -> bool
where
    Topic: Eq + Hash,
    Frame: Serialize,
{
    let Ok(json) = serde_json::to_string(frame) else {
        return false;
    };
    let send_result = tokio::select! {
        biased;
        _ = ctx.close_rx.changed() => {
            let close_reason = *ctx.close_rx.borrow();
            if let Some(reason) = close_reason {
                send_close_frame(&mut ctx.ws_tx, reason, ctx.close_flush_timeout).await;
            }
            return false;
        }
        _ = ctx.shutdown_rx.changed() => {
            if *ctx.shutdown_rx.borrow() {
                send_close_frame(&mut ctx.ws_tx, CloseReason::Shutdown, ctx.close_flush_timeout).await;
            }
            return false;
        }
        res = timeout(ctx.write_timeout, ctx.ws_tx.send(Message::Text(json.into()))) => res,
    };
    match send_result {
        Ok(Ok(())) => true,
        Ok(Err(_)) => false,
        Err(_) => {
            ctx.hub.remove(&ctx.topic, ctx.conn_id);
            ctx.close_tx.send_replace(Some(CloseReason::SlowConsumer));
            send_close_frame(
                &mut ctx.ws_tx,
                CloseReason::SlowConsumer,
                ctx.close_flush_timeout,
            )
            .await;
            false
        }
    }
}

async fn send_close_frame(
    ws_tx: &mut SplitSink<WebSocket, Message>,
    reason: CloseReason,
    flush_timeout: Duration,
) {
    let frame = CloseFrame {
        code: reason.code(),
        reason: reason.reason().into(),
    };
    let _ = timeout(flush_timeout, ws_tx.send(Message::Close(Some(frame)))).await;
    let _ = timeout(flush_timeout, ws_tx.close()).await;
}
