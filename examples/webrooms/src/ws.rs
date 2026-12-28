//! Authenticated WebSocket upgrade (`v = 2`), cursor replay before live mode,
//! durable command receipts, bounded writer task, slow-reader teardown, and
//! guaranteed subscription cleanup.

use std::sync::Arc;
use std::time::Duration;

use axum::extract::ws::{CloseFrame, Message, WebSocket};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use relega_room::group::GroupRefusal;
use tokio::sync::{mpsc, watch};
use tokio::time::timeout;

use crate::hub::{CloseReason, RoomService, RoomTurnError, Subscriber, SubscriberHub};
use crate::protocol::{ClientFrame, PROTOCOL_VERSION, Scope, ServerFrame};

const CLOSE_FLUSH_TIMEOUT: Duration = Duration::from_millis(250);

struct SubscriptionGuard {
    hub: Arc<SubscriberHub>,
    room_id: Arc<str>,
    conn_id: u64,
}

impl Drop for SubscriptionGuard {
    fn drop(&mut self) {
        self.hub.remove(&self.room_id, self.conn_id);
    }
}

struct WriterContext {
    ws_tx: SplitSink<WebSocket, Message>,
    out_rx: mpsc::Receiver<ServerFrame>,
    close_rx: watch::Receiver<Option<CloseReason>>,
    close_tx: watch::Sender<Option<CloseReason>>,
    shutdown_rx: watch::Receiver<bool>,
    hub: Arc<SubscriberHub>,
    room_id: Arc<str>,
    conn_id: u64,
    write_timeout: Duration,
}

/// Drive one authenticated WebSocket connection (`v = 2`) for `user` in `room_id`.
pub(crate) async fn handle_socket(
    socket: WebSocket,
    service: Arc<RoomService>,
    room_id: Arc<str>,
    user: Arc<str>,
    sub_id: String,
    last_cursor: Option<u64>,
) {
    let (mut ws_tx, mut ws_rx) = socket.split();
    let conn_id = service.hub().next_id();
    let (out_tx, out_rx) = mpsc::channel(service.config().outgoing_queue_capacity);
    let (close_tx, close_rx) = watch::channel(None::<CloseReason>);
    let mut shutdown_rx = service.subscribe_shutdown();

    let subscriber = Subscriber {
        conn_id,
        user: Arc::clone(&user),
        tx: out_tx.clone(),
        close_tx: close_tx.clone(),
    };

    // Authorize membership, compute missed cursor replay, and register live fan-out
    // atomically inside the room actor so no events are lost or reordered across the boundary.
    if let Err(err) = service
        .subscribe_socket(&room_id, subscriber, sub_id.clone(), last_cursor)
        .await
    {
        let reason = match err {
            RoomTurnError::Refusal(GroupRefusal::NotMember) => CloseReason::Revoked,
            _ => CloseReason::Shutdown,
        };
        send_close_frame(&mut ws_tx, reason).await;
        return;
    }

    let _guard = SubscriptionGuard {
        hub: Arc::clone(service.hub()),
        room_id: Arc::clone(&room_id),
        conn_id,
    };

    let mut writer = tokio::spawn(run_writer(WriterContext {
        ws_tx,
        out_rx,
        close_rx,
        close_tx: close_tx.clone(),
        shutdown_rx: shutdown_rx.clone(),
        hub: Arc::clone(service.hub()),
        room_id: Arc::clone(&room_id),
        conn_id,
        write_timeout: service.config().write_timeout,
    }));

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
        if !handle_client_text(
            &service, &room_id, &user, &sub_id, &text, &out_tx, &close_tx,
        )
        .await
        {
            break;
        }
    }

    drop(out_tx);
    if !writer_done {
        let _ = timeout(CLOSE_FLUSH_TIMEOUT * 2, &mut writer).await;
        writer.abort();
    }
}

async fn run_writer(mut ctx: WriterContext) {
    loop {
        let close_reason = *ctx.close_rx.borrow();
        if let Some(reason) = close_reason {
            send_close_frame(&mut ctx.ws_tx, reason).await;
            return;
        }
        if *ctx.shutdown_rx.borrow() {
            send_close_frame(&mut ctx.ws_tx, CloseReason::Shutdown).await;
            return;
        }
        tokio::select! {
            biased;
            _ = ctx.close_rx.changed() => {
                let close_reason = *ctx.close_rx.borrow();
                if let Some(reason) = close_reason {
                    send_close_frame(&mut ctx.ws_tx, reason).await;
                    return;
                }
            }
            _ = ctx.shutdown_rx.changed() => {
                if *ctx.shutdown_rx.borrow() {
                    send_close_frame(&mut ctx.ws_tx, CloseReason::Shutdown).await;
                    return;
                }
            }
            maybe_frame = ctx.out_rx.recv() => {
                let Some(frame) = maybe_frame else {
                    return;
                };
                if !write_or_evict(&mut ctx, &frame).await {
                    return;
                }
            }
        }
    }
}

async fn write_or_evict(ctx: &mut WriterContext, frame: &ServerFrame) -> bool {
    let Ok(json) = serde_json::to_string(frame) else {
        return false;
    };
    let send_result = tokio::select! {
        biased;
        _ = ctx.close_rx.changed() => {
            let close_reason = *ctx.close_rx.borrow();
            if let Some(reason) = close_reason {
                send_close_frame(&mut ctx.ws_tx, reason).await;
            }
            return false;
        }
        _ = ctx.shutdown_rx.changed() => {
            if *ctx.shutdown_rx.borrow() {
                send_close_frame(&mut ctx.ws_tx, CloseReason::Shutdown).await;
            }
            return false;
        }
        res = timeout(ctx.write_timeout, ctx.ws_tx.send(Message::Text(json.into()))) => res,
    };
    match send_result {
        Ok(Ok(())) => true,
        Ok(Err(_)) => false,
        Err(_) => {
            ctx.hub.remove(&ctx.room_id, ctx.conn_id);
            ctx.close_tx.send_replace(Some(CloseReason::SlowConsumer));
            send_close_frame(&mut ctx.ws_tx, CloseReason::SlowConsumer).await;
            false
        }
    }
}

async fn handle_client_text(
    service: &RoomService,
    room_id: &Arc<str>,
    user: &Arc<str>,
    sub_id: &str,
    raw: &str,
    out_tx: &mpsc::Sender<ServerFrame>,
    close_tx: &watch::Sender<Option<CloseReason>>,
) -> bool {
    let parsed: ClientFrame = match serde_json::from_str(raw) {
        Ok(frame) => frame,
        Err(_) => {
            return enqueue_or_kick(
                out_tx,
                close_tx,
                ServerFrame::error("bad_json", "expected versioned JSON frame"),
            );
        }
    };
    match parsed {
        ClientFrame::AckCursor { v, ack_cursor } => {
            if v != PROTOCOL_VERSION {
                return enqueue_or_kick(
                    out_tx,
                    close_tx,
                    ServerFrame::error("unsupported_version", "only protocol v=2 is supported"),
                );
            }
            if let Err(err) = service.ack_cursor(sub_id, room_id, ack_cursor) {
                return enqueue_or_kick(
                    out_tx,
                    close_tx,
                    ServerFrame::error("ack_failed", err.to_string()),
                );
            }
            true
        }
        ClientFrame::Command {
            v,
            scope,
            command_id,
            text,
        } => {
            handle_client_command(
                service, room_id, user, v, scope, command_id, text, out_tx, close_tx,
            )
            .await
        }
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "single-frame WS command dispatch helper keeps handle_client_text compact"
)]
async fn handle_client_command(
    service: &RoomService,
    room_id: &Arc<str>,
    user: &Arc<str>,
    version: u8,
    scope: Scope,
    command_id: Option<String>,
    text: String,
    out_tx: &mpsc::Sender<ServerFrame>,
    close_tx: &watch::Sender<Option<CloseReason>>,
) -> bool {
    if version != PROTOCOL_VERSION {
        return enqueue_or_kick(
            out_tx,
            close_tx,
            ServerFrame::error("unsupported_version", "only protocol v=2 is supported"),
        );
    }
    if text.trim().is_empty() {
        return enqueue_or_kick(
            out_tx,
            close_tx,
            ServerFrame::error("empty_message", "message text cannot be empty"),
        );
    }
    let result = match scope {
        Scope::Room => service
            .send_room_message(room_id, user, command_id.clone(), text)
            .await
            .map(|(_, receipt)| receipt),
        Scope::Private => {
            service
                .send_private_message(room_id, user, command_id.clone(), text)
                .await
        }
    };
    match result {
        Ok(Some(receipt)) => {
            if let Some(cid) = command_id {
                enqueue_or_kick(
                    out_tx,
                    close_tx,
                    ServerFrame::receipt(
                        room_id,
                        scope,
                        cid,
                        receipt.status,
                        receipt.seq,
                        receipt.reply,
                        receipt.detail,
                    ),
                )
            } else {
                true
            }
        }
        Ok(None) => true,
        Err(RoomTurnError::Refusal(GroupRefusal::NotMember)) => {
            close_tx.send_replace(Some(CloseReason::Revoked));
            false
        }
        Err(RoomTurnError::Refusal(refusal)) => enqueue_or_kick(
            out_tx,
            close_tx,
            ServerFrame::error("refused", format!("{refusal:?}")),
        ),
        Err(RoomTurnError::Overloaded(reason)) => enqueue_or_kick(
            out_tx,
            close_tx,
            ServerFrame::error("overloaded", reason.to_string()),
        ),
        Err(RoomTurnError::Storage(msg)) => {
            enqueue_or_kick(out_tx, close_tx, ServerFrame::error("storage", msg))
        }
        Err(RoomTurnError::NotFound | RoomTurnError::Stopped) => {
            close_tx.send_replace(Some(CloseReason::Shutdown));
            false
        }
    }
}

fn enqueue_or_kick(
    out_tx: &mpsc::Sender<ServerFrame>,
    close_tx: &watch::Sender<Option<CloseReason>>,
    frame: ServerFrame,
) -> bool {
    match out_tx.try_send(frame) {
        Ok(()) => true,
        Err(mpsc::error::TrySendError::Full(_)) => {
            close_tx.send_replace(Some(CloseReason::SlowConsumer));
            false
        }
        Err(mpsc::error::TrySendError::Closed(_)) => false,
    }
}

async fn send_close_frame(ws_tx: &mut SplitSink<WebSocket, Message>, reason: CloseReason) {
    let frame = CloseFrame {
        code: reason.code(),
        reason: reason.reason().into(),
    };
    let _ = timeout(CLOSE_FLUSH_TIMEOUT, ws_tx.send(Message::Close(Some(frame)))).await;
    let _ = timeout(CLOSE_FLUSH_TIMEOUT, ws_tx.close()).await;
}
