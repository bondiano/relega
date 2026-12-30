//! Kubernetes headless Service DNS seed discovery and dynamic endpoint resolution.
//!
//! Supports both fixed [`SocketAddr`] seeds and DNS `host:port` seed records (such as
//! Kubernetes `StatefulSet` headless Service pod FQDNs), startup retry with forward progress
//! when peers are still booting, and deterministic address selection for background refresh.

use std::fmt;
use std::future::Future;
use std::net::{IpAddr, SocketAddr};
use std::pin::Pin;
use std::str::FromStr;
use std::time::Duration;

use relega_cluster::NodeId;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::net::lookup_host;
use tokio::time::sleep;

/// Errors returned while parsing or resolving [`SeedEndpoint`] entries.
#[derive(Clone, Debug, Error, PartialEq, Eq)]
#[non_exhaustive]
pub enum DiscoveryError {
    /// Raw seed endpoint string failed syntax, hostname, or port validation.
    #[error("invalid seed endpoint `{raw}`: {reason}")]
    InvalidEndpoint {
        /// Original unparsed endpoint string.
        raw: String,
        /// Human-readable reason the input was rejected.
        reason: String,
    },
    /// Asynchronous DNS lookup failed or returned no usable socket addresses.
    #[error("failed to resolve seed `{host}:{port}`: {reason}")]
    ResolveFailed {
        /// Target hostname that failed to resolve.
        host: String,
        /// Target TCP port.
        port: u16,
        /// Diagnostic error returned by the resolver.
        reason: String,
    },
}

/// Configured peer seed endpoint: either a fixed [`SocketAddr`] or a DNS `host:port` record.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum SeedEndpoint {
    /// Fixed IPv4 or IPv6 socket address.
    Addr(SocketAddr),
    /// DNS hostname and TCP port resolved on startup and refreshed periodically.
    HostPort {
        /// Hostname or FQDN without URL scheme, whitespace, or port suffix.
        host: String,
        /// Non-zero TCP port.
        port: u16,
    },
}

impl SeedEndpoint {
    /// Construct a fixed [`SocketAddr`] seed endpoint.
    #[must_use]
    pub const fn addr(addr: SocketAddr) -> Self {
        Self::Addr(addr)
    }

    /// Construct a dynamic DNS `host:port` seed endpoint.
    #[must_use]
    pub fn host_port(host: impl Into<String>, port: u16) -> Self {
        Self::HostPort {
            host: host.into(),
            port,
        }
    }

    /// Parse `ip:port`, `[ipv6]:port`, or `hostname:port` into a [`SeedEndpoint`].
    ///
    /// Rejects empty inputs, empty hosts, port `0`, whitespace, URL schemes (such as
    /// `http://` or `tcp://`), unbracketed IPv6 addresses, and invalid DNS hostnames.
    pub fn parse(raw: &str) -> Result<Self, DiscoveryError> {
        let invalid = |reason: &str| DiscoveryError::InvalidEndpoint {
            raw: raw.to_owned(),
            reason: reason.to_owned(),
        };

        if raw.is_empty() {
            return Err(invalid("endpoint must not be empty"));
        }
        if raw.chars().any(char::is_whitespace) {
            return Err(invalid("endpoint must not contain whitespace"));
        }
        if raw.contains("://") {
            return Err(invalid("URL schemes are not allowed"));
        }

        if let Ok(addr) = raw.parse::<SocketAddr>() {
            if addr.port() == 0 {
                return Err(invalid("port must be non-zero"));
            }
            return Ok(Self::Addr(addr));
        }

        if raw.starts_with('[') || raw.contains(']') {
            return Err(invalid("invalid bracketed IPv6 socket address"));
        }

        let Some((host, port_str)) = raw.rsplit_once(':') else {
            return Err(invalid("missing `:port` suffix"));
        };
        if host.is_empty() {
            return Err(invalid("host must not be empty"));
        }
        if host.contains(':') {
            return Err(invalid(
                "unexpected `:` in host (bracket IPv6 addresses as `[ip]:port`)",
            ));
        }

        let port = parse_valid_port(port_str).ok_or_else(|| invalid("invalid or zero port"))?;

        if let Ok(ip) = host.parse::<IpAddr>() {
            return Ok(Self::Addr(SocketAddr::new(ip, port)));
        }

        validate_hostname(host).map_err(invalid)?;

        Ok(Self::HostPort {
            host: host.to_owned(),
            port,
        })
    }
}

impl FromStr for SeedEndpoint {
    type Err = DiscoveryError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

impl From<SocketAddr> for SeedEndpoint {
    fn from(addr: SocketAddr) -> Self {
        Self::Addr(addr)
    }
}

impl fmt::Display for SeedEndpoint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Addr(addr) => write!(f, "{addr}"),
            Self::HostPort { host, port } => write!(f, "{host}:{port}"),
        }
    }
}

fn parse_valid_port(port_str: &str) -> Option<u16> {
    if port_str.is_empty() || !port_str.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let port: u16 = port_str.parse().ok()?;
    if port == 0 {
        return None;
    }
    Some(port)
}

fn validate_hostname(host: &str) -> Result<(), &'static str> {
    let trimmed = host.strip_suffix('.').unwrap_or(host);
    if trimmed.is_empty() {
        return Err("host must not be empty");
    }
    if trimmed.len() > 253 {
        return Err("hostname exceeds 253 bytes");
    }
    let mut all_numeric_labels = true;
    for label in trimmed.split('.') {
        if label.is_empty() || label.len() > 63 {
            return Err("hostname contains empty or overly long label");
        }
        let bytes = label.as_bytes();
        let (Some(&first), Some(&last)) = (bytes.first(), bytes.last()) else {
            return Err("hostname contains empty label");
        };
        if !first.is_ascii_alphanumeric() || !last.is_ascii_alphanumeric() {
            return Err("hostname labels must start and end with an ASCII letter or digit");
        }
        if !bytes
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || *b == b'-')
        {
            return Err("hostname contains invalid character");
        }
        if !bytes.iter().all(u8::is_ascii_digit) {
            all_numeric_labels = false;
        }
    }
    if all_numeric_labels {
        return Err("invalid numeric host (use a valid IPv4 address or DNS hostname)");
    }
    Ok(())
}

/// Startup retry and periodic refresh configuration for DNS seed discovery.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DnsDiscoveryConfig {
    /// Maximum retry attempts after the initial startup lookup fails (`0` = single lookup).
    pub startup_retries: u32,
    /// Delay waited between failed startup lookup attempts.
    pub startup_retry_delay: Duration,
    /// Interval between background DNS re-resolution ticks (`Duration::ZERO` disables refresh).
    pub refresh_interval: Duration,
}

impl Default for DnsDiscoveryConfig {
    fn default() -> Self {
        Self {
            startup_retries: 10,
            startup_retry_delay: Duration::from_millis(500),
            refresh_interval: Duration::from_secs(15),
        }
    }
}

/// Object-safe asynchronous host resolver for [`SeedEndpoint::HostPort`] entries.
pub trait HostResolver: Send + Sync + 'static {
    /// Resolve `(host, port)` into candidate socket addresses.
    fn resolve(
        &self,
        host: &str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, String>> + Send + '_>>;
}

/// Default [`HostResolver`] backed by `tokio::net::lookup_host`.
#[derive(Clone, Copy, Debug, Default)]
pub struct TokioHostResolver;

impl HostResolver for TokioHostResolver {
    fn resolve(
        &self,
        host: &str,
        port: u16,
    ) -> Pin<Box<dyn Future<Output = Result<Vec<SocketAddr>, String>> + Send + '_>> {
        let target = (host.to_owned(), port);
        Box::pin(async move {
            lookup_host(target)
                .await
                .map(Iterator::collect)
                .map_err(|err| err.to_string())
        })
    }
}

/// Result of resolving configured [`SeedEndpoint`] entries at startup.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ResolvedSeeds {
    /// Seed peers successfully resolved to concrete socket addresses.
    pub resolved: Vec<(NodeId, SocketAddr)>,
    /// Seed peers that remained unresolved after startup retries (retried by periodic refresh).
    pub unresolved: Vec<(NodeId, SeedEndpoint, DiscoveryError)>,
}

impl ResolvedSeeds {
    /// Returns `true` when all configured seed endpoints resolved cleanly.
    #[must_use]
    pub fn is_complete(&self) -> bool {
        self.unresolved.is_empty()
    }
}

/// Deterministically select one socket address from DNS records, preferring IPv4 over IPv6
/// and breaking ties by ascending [`SocketAddr`] order.
#[must_use]
pub(crate) fn select_best_addr(addrs: &[SocketAddr]) -> Option<SocketAddr> {
    addrs
        .iter()
        .copied()
        .min_by_key(|addr| (addr.is_ipv6(), *addr))
}

/// Resolve a single `host:port` seed using `resolver` and deterministic address selection.
pub(crate) async fn resolve_host_port(
    host: &str,
    port: u16,
    resolver: &dyn HostResolver,
) -> Result<SocketAddr, DiscoveryError> {
    match resolver.resolve(host, port).await {
        Ok(addrs) => select_best_addr(&addrs).ok_or_else(|| DiscoveryError::ResolveFailed {
            host: host.to_owned(),
            port,
            reason: "resolver returned no addresses".to_owned(),
        }),
        Err(reason) => Err(DiscoveryError::ResolveFailed {
            host: host.to_owned(),
            port,
            reason,
        }),
    }
}

/// Resolve all configured `endpoints` using `resolver` and `config`'s startup retry policy.
///
/// Fixed [`SeedEndpoint::Addr`] entries succeed immediately without invoking `resolver`.
/// Dynamic [`SeedEndpoint::HostPort`] entries are tried once initially and retried up to
/// `config.startup_retries` additional times, sleeping `config.startup_retry_delay` between
/// failed attempts. Endpoints still failing after the retry budget are returned in
/// [`ResolvedSeeds::unresolved`] so cluster startup makes forward progress while periodic
/// refresh keeps retrying.
pub async fn resolve_seed_endpoints(
    endpoints: &[(NodeId, SeedEndpoint)],
    resolver: &dyn HostResolver,
    config: &DnsDiscoveryConfig,
) -> ResolvedSeeds {
    let mut resolved_slots: Vec<Option<(NodeId, SocketAddr)>> = vec![None; endpoints.len()];
    let mut pending: Vec<(usize, NodeId, String, u16)> = Vec::new();

    for (idx, (node_id, endpoint)) in endpoints.iter().enumerate() {
        match endpoint {
            SeedEndpoint::Addr(addr) => {
                resolved_slots[idx] = Some((*node_id, *addr));
            }
            SeedEndpoint::HostPort { host, port } => {
                pending.push((idx, *node_id, host.clone(), *port));
            }
        }
    }

    let mut last_errors: Vec<(NodeId, SeedEndpoint, DiscoveryError)> = Vec::new();

    for attempt in 0..=config.startup_retries {
        if pending.is_empty() {
            break;
        }
        let mut next_pending = Vec::new();
        last_errors.clear();
        for (idx, node_id, host, port) in pending {
            match resolve_host_port(&host, port, resolver).await {
                Ok(addr) => {
                    resolved_slots[idx] = Some((node_id, addr));
                }
                Err(err) => {
                    last_errors.push((
                        node_id,
                        SeedEndpoint::HostPort {
                            host: host.clone(),
                            port,
                        },
                        err,
                    ));
                    next_pending.push((idx, node_id, host, port));
                }
            }
        }
        pending = next_pending;
        if pending.is_empty() || attempt == config.startup_retries {
            break;
        }
        if !config.startup_retry_delay.is_zero() {
            sleep(config.startup_retry_delay).await;
        }
    }

    ResolvedSeeds {
        resolved: resolved_slots.into_iter().flatten().collect(),
        unresolved: last_errors,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn select_best_addr_prefers_ipv4_then_sorted_order() {
        let v6_low: SocketAddr = "[::1]:7000".parse().expect("v6");
        let v4_high: SocketAddr = "10.0.0.9:7000".parse().expect("v4 high");
        let v4_low: SocketAddr = "10.0.0.2:7000".parse().expect("v4 low");

        assert_eq!(select_best_addr(&[]), None);
        assert_eq!(select_best_addr(&[v6_low, v4_high, v4_low]), Some(v4_low));
        assert_eq!(
            select_best_addr(&["[2001:db8::2]:7000".parse().expect("v6"), v6_low]),
            Some(v6_low)
        );
    }
}
