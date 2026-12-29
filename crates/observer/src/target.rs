//! Transport-agnostic inspect node targets, actor list query parameters, and
//! decoded SSE messages shared across native HTTP/UDS runners and browser WASM.

use std::fmt::Write as _;
#[cfg(all(feature = "native", unix))]
use std::path::PathBuf;

use relega_inspect_wire::wire::{RuntimeEventWire, TapEventWire};
use thiserror::Error;

/// Error parsing a node endpoint URL.
#[derive(Clone, Debug, PartialEq, Eq, Error)]
#[error("invalid inspect URL `{0}`")]
pub struct InvalidEndpointUrl(pub String);

/// Transport endpoint for a single `relega-inspect` node.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Endpoint {
    /// HTTP/1.1 over TCP (typically loopback `127.0.0.1:9091`).
    Tcp {
        /// Target hostname or IP literal.
        host: String,
        /// Target TCP port.
        port: u16,
    },
    /// HTTP/1.1 over a local Unix domain socket.
    #[cfg(all(feature = "native", unix))]
    Uds {
        /// Filesystem path to the bound socket.
        path: PathBuf,
    },
    /// In-memory virtual node (used by browser WASM simulation & Chaos Lab).
    Virtual {
        /// Logical node name (e.g. `"node-1"`).
        name: String,
    },
}

impl Endpoint {
    /// Parse an HTTP URL such as `http://127.0.0.1:9091` or `127.0.0.1:9091`.
    pub fn parse_http_url(raw: &str) -> Result<Self, InvalidEndpointUrl> {
        let stripped = raw
            .trim()
            .strip_prefix("http://")
            .unwrap_or_else(|| raw.trim());
        let authority = stripped.split('/').next().unwrap_or("");
        if authority.is_empty() {
            return Err(InvalidEndpointUrl(raw.to_owned()));
        }
        let (host, port) = if let Some(rest) = authority.strip_prefix('[') {
            let Some((h, p_part)) = rest.split_once("]:") else {
                return Err(InvalidEndpointUrl(raw.to_owned()));
            };
            let port = p_part
                .parse::<u16>()
                .map_err(|_| InvalidEndpointUrl(raw.to_owned()))?;
            (h.to_owned(), port)
        } else if let Some((h, p_str)) = authority.rsplit_once(':') {
            let port = p_str
                .parse::<u16>()
                .map_err(|_| InvalidEndpointUrl(raw.to_owned()))?;
            (h.to_owned(), port)
        } else {
            (authority.to_owned(), 9091)
        };
        if host.is_empty() {
            return Err(InvalidEndpointUrl(raw.to_owned()));
        }
        Ok(Self::Tcp { host, port })
    }

    /// HTTP `Host` header value for native HTTP/1.1 requests.
    #[must_use]
    pub fn host_header(&self) -> String {
        match self {
            Self::Tcp { host, port } => format!("{host}:{port}"),
            #[cfg(all(feature = "native", unix))]
            Self::Uds { .. } => String::from("localhost"),
            Self::Virtual { name } => name.clone(),
        }
    }

    /// Short display label for the node switcher bar.
    #[must_use]
    pub fn display_label(&self) -> String {
        match self {
            Self::Tcp { host, port } => format!("{host}:{port}"),
            #[cfg(all(feature = "native", unix))]
            Self::Uds { path } => path
                .file_name()
                .and_then(|s| s.to_str())
                .map_or_else(|| path.display().to_string(), ToOwned::to_owned),
            Self::Virtual { name } => name.clone(),
        }
    }
}

/// Configured target node for the multi-node switcher.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NodeTarget {
    /// Display label in the switcher bar.
    pub label: String,
    /// Network, Unix socket, or virtual endpoint.
    pub endpoint: Endpoint,
    /// Optional Bearer authentication token.
    pub token: Option<String>,
}

/// Filter parameters for `GET /_relega/actors`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActorsQueryParams {
    /// Minimum stuck turn duration in milliseconds.
    pub stuck_ms: Option<u64>,
    /// Minimum mailbox depth.
    pub min_queue: Option<usize>,
    /// Filter by quarantined state.
    pub quarantined: Option<bool>,
    /// Substring search query.
    pub search: String,
    /// Sort column (`"key"`, `"queue"`, `"turns"`, `"errors"`, `"latency"`, `"stuck"`).
    pub sort: &'static str,
}

impl ActorsQueryParams {
    /// Serialize into a URL query string starting with `?` (or empty if default).
    #[must_use]
    pub fn to_query_string(&self) -> String {
        let mut qs = String::new();
        let push_sep = |buf: &mut String| {
            if buf.is_empty() {
                buf.push('?');
            } else {
                buf.push('&');
            }
        };
        if let Some(ms) = self.stuck_ms {
            push_sep(&mut qs);
            let _ = write!(qs, "stuck_ms={ms}");
        }
        if let Some(min_q) = self.min_queue {
            push_sep(&mut qs);
            let _ = write!(qs, "min_queue={min_q}");
        }
        if let Some(q) = self.quarantined {
            push_sep(&mut qs);
            let _ = write!(qs, "quarantined={q}");
        }
        if !self.search.trim().is_empty() {
            push_sep(&mut qs);
            let _ = write!(qs, "q={}", percent_encode(self.search.trim()));
        }
        if !self.sort.is_empty() {
            push_sep(&mut qs);
            let _ = write!(qs, "sort={}", self.sort);
        }
        qs
    }
}

/// Decoded live event arriving from an SSE stream.
#[derive(Clone, Debug)]
pub enum SseMessage {
    /// Targeted actor turn tap frame (`event: tap`).
    Tap(TapEventWire),
    /// Global runtime event frame (`event: runtime`).
    Runtime(RuntimeEventWire),
    /// Local transport status notice.
    Notice(String),
}

/// Percent-encode a path or query component (RFC 3986 unreserved characters preserved).
#[must_use]
pub fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            let _ = write!(out, "%{byte:02X}");
        }
    }
    out
}
