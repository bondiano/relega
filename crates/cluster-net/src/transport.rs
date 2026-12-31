//! Dependency-injected peer transport abstraction for [`crate::ClusterNode`].
//!
//! Production runs use [`TokioTcpTransport`] (configuring `TCP_NODELAY` and `SO_KEEPALIVE`).
//! Deterministic Level-3 simulations (such as `turmoil`) inject a custom [`PeerTransport`]
//! implementation through [`crate::NodeConfig::with_transport`] with zero `cfg(test)` branching.

use std::fmt;
use std::future::Future;
use std::io;
use std::net::SocketAddr;
use std::pin::Pin;
use std::time::Duration;

use socket2::{SockRef, TcpKeepalive};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::{TcpListener, TcpStream};

const TCP_KEEPALIVE_IDLE: Duration = Duration::from_secs(10);
const TCP_KEEPALIVE_INTERVAL: Duration = Duration::from_secs(3);

/// Trait object combining `AsyncRead + AsyncWrite + Unpin + Send` for peer TCP/simulated streams.
pub trait PeerStream: AsyncRead + AsyncWrite + Unpin + Send {}

impl<T: AsyncRead + AsyncWrite + Unpin + Send> PeerStream for T {}

/// Boxed peer byte stream accepted from a [`PeerListener`] or dialed by a [`PeerTransport`].
pub type BoxedPeerStream = Pin<Box<dyn PeerStream>>;

/// Future returned by [`PeerTransport`] and [`PeerListener`] methods.
pub type TransportFuture<'a, T> = Pin<Box<dyn Future<Output = io::Result<T>> + Send + 'a>>;

/// Bound server listener accepting inbound peer byte streams.
pub trait PeerListener: Send + Sync {
    /// Local bound socket address.
    fn local_addr(&self) -> io::Result<SocketAddr>;

    /// Accept the next inbound peer connection and its remote socket address.
    fn accept(&self) -> TransportFuture<'_, (BoxedPeerStream, SocketAddr)>;
}

/// Pluggable async transport layer powering [`crate::ClusterNode`] listeners and peer dials.
pub trait PeerTransport: Send + Sync + fmt::Debug {
    /// Bind a listener on `addr`.
    fn bind(&self, addr: SocketAddr) -> TransportFuture<'_, Box<dyn PeerListener>>;

    /// Dial an outbound connection to `addr`.
    fn connect(&self, addr: SocketAddr) -> TransportFuture<'_, BoxedPeerStream>;
}

fn configure_tcp_stream(stream: &TcpStream) {
    let _ = stream.set_nodelay(true);
    let keepalive = TcpKeepalive::new()
        .with_time(TCP_KEEPALIVE_IDLE)
        .with_interval(TCP_KEEPALIVE_INTERVAL);
    let _ = SockRef::from(stream).set_tcp_keepalive(&keepalive);
}

struct TokioPeerListener {
    inner: TcpListener,
}

impl PeerListener for TokioPeerListener {
    fn local_addr(&self) -> io::Result<SocketAddr> {
        self.inner.local_addr()
    }

    fn accept(&self) -> TransportFuture<'_, (BoxedPeerStream, SocketAddr)> {
        Box::pin(async move {
            let (stream, remote) = self.inner.accept().await?;
            configure_tcp_stream(&stream);
            Ok((Box::pin(stream) as BoxedPeerStream, remote))
        })
    }
}

/// Default production [`PeerTransport`] backed by Tokio TCP sockets with `TCP_NODELAY` and
/// `SO_KEEPALIVE` enabled on every inbound and outbound connection.
#[derive(Clone, Copy, Debug, Default)]
pub struct TokioTcpTransport;

impl PeerTransport for TokioTcpTransport {
    fn bind(&self, addr: SocketAddr) -> TransportFuture<'_, Box<dyn PeerListener>> {
        Box::pin(async move {
            let inner = TcpListener::bind(addr).await?;
            Ok(Box::new(TokioPeerListener { inner }) as Box<dyn PeerListener>)
        })
    }

    fn connect(&self, addr: SocketAddr) -> TransportFuture<'_, BoxedPeerStream> {
        Box::pin(async move {
            let stream = TcpStream::connect(addr).await?;
            configure_tcp_stream(&stream);
            Ok(Box::pin(stream) as BoxedPeerStream)
        })
    }
}
