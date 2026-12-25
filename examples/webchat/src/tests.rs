//! Real loopback handshakes and text frames through the same HTTP service as main.
use std::net::Ipv4Addr;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::timeout;
use tokio_tungstenite::tungstenite::{Error, Message, client::IntoClientRequest};
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use super::{Failure, MAX_BYTES, run};

type Client = WebSocketStream<MaybeTlsStream<TcpStream>>;

async fn start() -> (String, oneshot::Sender<()>, JoinHandle<Result<(), Failure>>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("bind");
    let url = format!("ws://{}/ws", listener.local_addr().expect("address"));
    let (stop, closed) = oneshot::channel();
    let server = tokio::spawn(run(listener, async {
        let _ = closed.await;
    }));
    (url, stop, server)
}

async fn exchange(socket: &mut Client, input: &str, expected: &str) {
    socket
        .send(Message::Text(input.into()))
        .await
        .expect("send");
    let frame = timeout(Duration::from_secs(3), socket.next())
        .await
        .expect("reply in time")
        .expect("socket open")
        .expect("read");
    assert_eq!(frame, Message::Text(expected.into()));
}

#[tokio::test]
async fn registration_survives_reconnect_and_keeps_other_conversations_separate() {
    let (url, stop, server) = start().await;
    let first = format!("{url}?session=first");
    let (mut a, _) = connect_async(&first).await.expect("first");
    let (mut b, _) = connect_async(format!("{url}?session=second"))
        .await
        .expect("second");
    exchange(&mut a, "/visit", "Room visits: 1").await;
    exchange(&mut a, "/name", "What is your name?").await;
    exchange(&mut b, "/name", "What is your name?").await;
    exchange(&mut a, "  Аня  ", "Save name Аня?").await;
    a.close(None).await.expect("disconnect");
    exchange(&mut b, "Sam", "Save name Sam?").await;
    let (mut a, _) = connect_async(&first).await.expect("reconnect");
    exchange(&mut a, "/visit", "Room visits: 2").await;
    exchange(&mut b, "/visit", "Room visits: 1").await;
    exchange(&mut a, "yes", "Done").await;
    exchange(&mut b, "no", "Let's try again").await;
    exchange(&mut b, "/cancel", "Cancelled").await;
    exchange(&mut a, "/name", "Your name is Аня").await;
    exchange(&mut a, "/reset", "Profile cleared. Send /name to begin.").await;
    exchange(&mut a, "/visit", "Room visits: 1").await;
    exchange(&mut a, "/name", "What is your name?").await;
    drop((a, b));
    stop.send(()).expect("signal shutdown");
    timeout(Duration::from_secs(3), server)
        .await
        .expect("shutdown")
        .expect("join")
        .expect("server");
}

#[tokio::test]
async fn invalid_keys_and_cross_site_browser_requests_fail_before_upgrade() {
    let (url, stop, server) = start().await;
    for (query, expected) in [
        ("", 400),
        ("?session=", 400),
        ("?session=a&session=b", 400),
        ("?session=user", 403),
    ] {
        let mut request = format!("{url}{query}")
            .into_client_request()
            .expect("request");
        if expected == 403 {
            request
                .headers_mut()
                .insert("origin", "https://example.org".parse().expect("origin"));
        }
        let Err(Error::Http(response)) = connect_async(request).await else {
            panic!("expected HTTP rejection")
        };
        assert_eq!(response.status(), expected);
    }
    stop.send(()).expect("signal shutdown");
    server.await.expect("join").expect("server");
}

#[tokio::test]
async fn simultaneous_connections_share_state_and_reply_to_the_requesting_socket() {
    let (url, stop, server) = start().await;
    let room = format!("{url}?session=room-1");
    let (mut first, _) = connect_async(&room).await.expect("first");
    let (mut second, _) = connect_async(&room).await.expect("second");
    exchange(&mut first, "/name", "What is your name?").await;
    exchange(&mut second, "Mira", "Save name Mira?").await;
    exchange(&mut first, "/visit", "Room visits: 1").await;
    exchange(&mut second, "yes", "Done").await;
    exchange(&mut first, "/name", "Your name is Mira").await;
    drop((first, second));
    stop.send(()).expect("signal shutdown");
    server.await.expect("join").expect("server");
}

#[tokio::test]
async fn only_complete_bounded_text_messages_reach_the_actor() {
    let (url, stop, server) = start().await;
    let room = format!("{url}?session=frame_limit");
    for invalid in [
        Message::Binary(b"/name".to_vec().into()),
        Message::Text(format!("/name{}", " ".repeat(MAX_BYTES)).into()),
    ] {
        let (mut socket, _) = connect_async(&room).await.expect("client");
        socket.send(invalid).await.expect("send invalid frame");
        let closed = timeout(Duration::from_secs(3), socket.next())
            .await
            .expect("disconnect");
        assert!(matches!(
            closed,
            None | Some(Err(_) | Ok(Message::Close(_)))
        ));
    }
    let (mut socket, _) = connect_async(&room).await.expect("valid client");
    let text = format!("/name{}", " ".repeat(MAX_BYTES - "/name".len()));
    exchange(&mut socket, &text, "What is your name?").await;
    drop(socket);
    stop.send(()).expect("signal shutdown");
    server.await.expect("join").expect("server");
}
