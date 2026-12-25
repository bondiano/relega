//! A local WebSocket adapter. Only the session ID crosses connection lifetimes.

use std::error::Error;
use std::net::Ipv4Addr;
use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::extract::RawQuery;
use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::http::{HeaderMap, StatusCode, header::ORIGIN};
use axum::response::{Html, Response};
use axum::routing::get;
use axum::serve;
use relega_core::bot::{Bot, Program};
use relega_core::domain::Address;
use relega_room::{RoomBot, Session, TextFrame};
use relega_tokio::{Registry, Rejected, Ticket};
use tokio::net::TcpListener;
use tokio::signal::ctrl_c;
use tokio::sync::mpsc::{Sender, channel, error::TrySendError};

const MAX_BYTES: usize = 1024;
type Failure = Box<dyn Error + Send + Sync>;

struct Input {
    session: Arc<str>,
    text: String,
    reply: Sender<String>,
}

impl TextFrame for Input {
    type Error = TrySendError<String>;

    fn text(&self) -> &str {
        &self.text
    }

    fn enqueue(&self, reply: String) -> Result<(), Self::Error> {
        self.reply.try_send(reply)
    }
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Failure> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 3000)).await?;
    println!("Open http://{}/ in your browser", listener.local_addr()?);
    run(listener, async {
        let _ = ctrl_c().await;
    })
    .await
}

async fn run(
    listener: TcpListener,
    stop: impl Future<Output = ()> + Send + 'static,
) -> Result<(), Failure> {
    let program = Bot::new(()).plugin(RoomBot);
    let actors = Registry::keyed(program, Session::default, |input: &Input| {
        Some(Address {
            namespace: 1,
            id: input.session.clone(),
        })
    })
    .max_actors(256)
    .start()?;

    let registry = actors.clone();
    let port = listener.local_addr()?.port();
    let app = Router::new()
        .route("/", get(async || Html(include_str!("../index.html"))))
        .route(
            "/ws",
            get(
                async move |ws: WebSocketUpgrade, headers: HeaderMap, RawQuery(query): RawQuery| {
                    let session = session_id(query.as_deref(), &headers, port)?;
                    let response = ws
                        .max_message_size(MAX_BYTES)
                        .max_frame_size(MAX_BYTES)
                        .on_upgrade(move |socket| {
                            chat(socket, session, move |event| registry.try_dispatch(event))
                        });
                    Ok::<Response, StatusCode>(response)
                },
            ),
        );

    let result = serve(listener, app).with_graceful_shutdown(stop).await;
    if !actors.shutdown(Duration::from_secs(3)).await {
        return Err("actors did not drain before shutdown".into());
    }
    Ok(result?)
}

// This loopback demo accepts opaque IDs. A deployed app must authorize the session.
fn session_id(query: Option<&str>, headers: &HeaderMap, port: u16) -> Result<Arc<str>, StatusCode> {
    if let Some(origin) = headers.get(ORIGIN)
        && origin != format!("http://127.0.0.1:{port}").as_str()
        && origin != format!("http://localhost:{port}").as_str()
    {
        return Err(StatusCode::FORBIDDEN);
    }
    query
        .and_then(|query| query.strip_prefix("session="))
        .filter(|id| (1..=64).contains(&id.len()))
        .filter(|id| {
            id.bytes()
                .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
        })
        .map(Arc::from)
        .ok_or(StatusCode::BAD_REQUEST)
}

async fn chat(
    mut socket: WebSocket,
    session: Arc<str>,
    dispatch: impl Fn(Input) -> Result<Ticket<TrySendError<String>>, Rejected<Input>>,
) {
    // At most one outstanding turn per socket. Two sockets can still share one actor.
    let (reply, mut replies) = channel(1);
    while let Some(Ok(frame)) = socket.recv().await {
        let text = match frame {
            Message::Text(text) => text.to_string(),
            Message::Ping(_) | Message::Pong(_) => continue,
            Message::Close(_) | Message::Binary(_) => break,
        };
        let input = Input {
            session: session.clone(),
            text,
            reply: reply.clone(),
        };
        let response = match dispatch(input) {
            Ok(ticket) => {
                if ticket.await.is_err() {
                    break;
                }
                let Ok(response) = replies.try_recv() else {
                    break;
                };
                response
            }
            Err(rejected) => format!("Message not accepted ({}). Try again.", rejected.reason),
        };
        if socket.send(Message::Text(response.into())).await.is_err() {
            break;
        }
    }
}

#[cfg(test)]
mod tests;
