//! Pure-Rust Kubernetes `preStop` graceful-drain HTTP/1.1 client (`--drain`).
//!
//! Eliminates `/bin/sh` and `curl` dependencies inside hardened or `distroless` cluster
//! container images: connects directly over TCP to the local `relega-inspect` admin socket,
//! sends `POST /_relega/cluster/drain` with optional `Authorization: Bearer <token>`, fails
//! loudly with a non-zero exit code on any HTTP error, and sleeps `grace_secs` so peers can
//! finish observing `Draining` before `SIGTERM`.

use std::error::Error;
use std::fmt;
use std::io;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::{sleep, timeout};

/// Errors executing the pure-Rust `--drain` preStop client.
#[derive(Debug)]
pub enum DrainCliError {
    /// Failed to connect, send, or read from the local `relega-inspect` endpoint.
    Io(io::Error),
    /// Admin endpoint did not finish within timeout.
    TimedOut,
    /// Admin endpoint returned a non-2xx HTTP status or malformed HTTP response.
    HttpStatus {
        /// Parsed HTTP status code (`0` if status line could not be parsed).
        status: u16,
        /// Response excerpt for operator logs.
        body: String,
    },
}

impl fmt::Display for DrainCliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "drain HTTP I/O error: {err}"),
            Self::TimedOut => write!(f, "drain HTTP request timed out"),
            Self::HttpStatus { status, body } => {
                write!(f, "drain endpoint returned HTTP {status}: {body}")
            }
        }
    }
}

impl Error for DrainCliError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            Self::TimedOut | Self::HttpStatus { .. } => None,
        }
    }
}

impl From<io::Error> for DrainCliError {
    fn from(value: io::Error) -> Self {
        Self::Io(value)
    }
}

/// Send `POST /_relega/cluster/drain` to `inspect_addr` (for example `"127.0.0.1:9091"`),
/// verify a `2xx` HTTP response, and sleep `grace_secs` if non-zero.
pub async fn run_drain_http(
    inspect_addr: &str,
    bearer_token: Option<&str>,
    grace_secs: u64,
    request_timeout: Duration,
) -> Result<String, DrainCliError> {
    let mut stream = timeout(request_timeout, TcpStream::connect(inspect_addr))
        .await
        .map_err(|_| DrainCliError::TimedOut)??;

    let mut req = format!(
        "POST /_relega/cluster/drain HTTP/1.1\r\nHost: {inspect_addr}\r\nContent-Length: 0\r\nConnection: close\r\n"
    );
    if let Some(tok) = bearer_token.map(str::trim).filter(|t| !t.is_empty()) {
        req.push_str("Authorization: Bearer ");
        req.push_str(tok);
        req.push_str("\r\n");
    }
    req.push_str("\r\n");

    timeout(request_timeout, stream.write_all(req.as_bytes()))
        .await
        .map_err(|_| DrainCliError::TimedOut)??;
    timeout(request_timeout, stream.flush())
        .await
        .map_err(|_| DrainCliError::TimedOut)??;

    let mut raw = Vec::new();
    let read_res = timeout(request_timeout, stream.read_to_end(&mut raw))
        .await
        .map_err(|_| DrainCliError::TimedOut)?;
    let _ = read_res?;

    let text = String::from_utf8_lossy(&raw).into_owned();
    let status_line = text.lines().next().unwrap_or_default();
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    let body = text
        .split_once("\r\n\r\n")
        .map_or(text.as_str(), |(_, b)| b)
        .trim()
        .to_owned();

    if !(200..300).contains(&status_code) {
        return Err(DrainCliError::HttpStatus {
            status: status_code,
            body,
        });
    }

    if grace_secs > 0 {
        sleep(Duration::from_secs(grace_secs)).await;
    }
    Ok(body)
}
