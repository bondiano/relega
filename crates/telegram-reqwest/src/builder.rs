//! Configuration for a single bot and its reusable HTTP connection pool.

use relega_telegram_http::{Config, TelegramEnvironment};
use reqwest::{Client, ClientBuilder, redirect, retry};
use std::fmt;
use std::time::Duration;

use crate::{ReqwestTransport, TransportError};

/// Configuration returned by [`ReqwestTransport::builder`]. Validation occurs on build.
#[must_use]
pub struct Builder {
    config: Config,
}

impl fmt::Debug for Builder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Builder").finish_non_exhaustive()
    }
}

impl Builder {
    pub(super) fn new(token: String) -> Self {
        Self {
            config: Config::new(token),
        }
    }

    /// Set a trusted HTTPS endpoint, optionally with a path prefix.
    /// Plain HTTP is permitted only on loopback.
    pub fn base_url(mut self, url: impl Into<String>) -> Self {
        self.config.base_url = url.into();
        self
    }

    /// Select Telegram's production or test DC environment (`/bot<token>/test/<method>`).
    pub const fn environment(mut self, environment: TelegramEnvironment) -> Self {
        self.config.environment = environment;
        self
    }

    /// Limit connection establishment. Defaults to ten seconds.
    pub const fn connect_timeout(mut self, timeout: Duration) -> Self {
        self.config.connect_timeout = timeout;
        self
    }

    /// Set a hard deadline for each exchange, including the response body.
    /// By default the deadline is 30 seconds or the poll timeout plus five seconds,
    /// whichever is longer. Explicit deadlines must cover that polling margin.
    pub const fn timeout(mut self, timeout: Duration) -> Self {
        self.config.timeout = Some(timeout);
        self
    }

    /// Limit the buffered Bot API response, including responses without Content-Length.
    /// Defaults to 16 MiB. This limit does not apply to outgoing file parts.
    pub const fn max_response_bytes(mut self, limit: usize) -> Self {
        self.config.max_response_bytes = limit;
        self
    }

    /// Create a transport with a platform TLS connector.
    pub fn build(self) -> Result<ReqwestTransport, TransportError> {
        self.build_with(Client::builder().tls_backend_native())
    }

    /// Provide an HTTP builder to configure a proxy, certificate roots or pool.
    /// The transport sets its own deadlines and disables redirects, wire logging
    /// and automatic retries. Use one transport and clone it to share the pool.
    pub fn build_with(self, http: ClientBuilder) -> Result<ReqwestTransport, TransportError> {
        let endpoint = self.config.validate()?;
        let http = http
            .connect_timeout(endpoint.connect_timeout)
            .redirect(redirect::Policy::none())
            .referer(false)
            .connection_verbose(false)
            .retry(retry::never())
            .build()
            .map_err(|_| TransportError::Build)?;
        Ok(ReqwestTransport { http, endpoint })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        Telegram, Transport,
        client::{
            ClientError, Execute,
            requests::{GetMe, GetUpdates},
        },
    };
    use std::{
        error::Error,
        pin::pin,
        task::{Context, Poll, Waker},
    };
    use tokio::net::TcpListener;

    const TOKEN: &str = "123:test_secret";

    #[test]
    fn only_valid_tokens_and_trusted_endpoints_reach_http() {
        for token in [
            "",
            "123",
            ":abc",
            "id:abc",
            "123:",
            "123:abc/def",
            "123:x?y",
            "123:a\n",
        ] {
            let error = ReqwestTransport::builder(token)
                .build()
                .expect_err("bad token");
            assert!(matches!(error, TransportError::InvalidToken));
        }
        for base in [
            "not a URL",
            "https://u:p@host",
            "https://host?q=token",
            "https://host#fragment",
            "http://example.org",
            "http://localhost.example.org",
            "ftp://localhost",
        ] {
            let error = ReqwestTransport::builder(TOKEN)
                .base_url(base)
                .build()
                .expect_err("bad base");
            assert!(matches!(error, TransportError::InvalidBaseUrl));
        }
        for base in [
            "http://[::1]:8080",
            "http://127.0.0.1",
            "http://localhost",
            "https://example.org",
        ] {
            assert!(
                ReqwestTransport::builder(TOKEN)
                    .base_url(base)
                    .build()
                    .is_ok()
            );
        }
    }

    #[test]
    fn timeouts_are_checked_before_building_the_pool() {
        for bad in [Duration::ZERO, Duration::MAX] {
            assert!(matches!(
                ReqwestTransport::builder(TOKEN).timeout(bad).build(),
                Err(TransportError::InvalidTimeout)
            ));
        }
    }

    #[test]
    fn outside_tokio_the_first_poll_returns_a_diagnostic() {
        let api = crate::telegram(TOKEN).expect("construction needs no runtime");
        let mut cx = Context::from_waker(Waker::noop());
        let Poll::Ready(Err(error)) = pin!(api.execute(GetMe::new())).poll(&mut cx) else {
            panic!("missing runtime should fail immediately");
        };
        assert!(matches!(
            error,
            ClientError::Transport {
                cause: TransportError::MissingRuntime,
                ..
            }
        ));
        assert!(error.to_string().contains("Tokio"));
    }

    #[tokio::test]
    async fn failures_do_not_expose_the_credential_bearing_url() {
        let socket = TcpListener::bind("127.0.0.1:0").await.expect("loopback");
        let address = socket.local_addr().expect("local address");
        drop(socket);
        let builder = ReqwestTransport::builder(TOKEN)
            .base_url(format!("http://{address}/private"))
            .timeout(Duration::from_secs(3));
        assert!(!format!("{builder:?}").contains(TOKEN));
        let transport = builder
            .build_with(Client::builder().no_proxy())
            .expect("client");
        assert!(!format!("{transport:?}").contains(TOKEN));
        let invalid = transport
            .post_json("../bad", vec![])
            .await
            .expect_err("bad method");
        assert!(matches!(invalid, TransportError::InvalidMethod));

        let client = Telegram::new(transport);
        let error = client
            .execute(GetUpdates::new().timeout(30))
            .await
            .expect_err("short deadline");
        assert!(matches!(
            error,
            ClientError::Transport {
                cause: TransportError::PollTimeout { .. },
                ..
            }
        ));
        assert!(error.to_string().contains("at least 35s"));
        let error = client.execute(GetMe::new()).await.expect_err("closed port");
        let ClientError::Transport { cause, .. } = &error else {
            panic!("expected a transport failure");
        };
        assert!(matches!(cause, TransportError::Connect));
        assert!(cause.source().is_none() && error.source().is_none());
        let output = format!("{error} {error:?} {cause} {cause:?}");
        assert!(!output.contains(TOKEN) && !output.contains("private"));
    }
}
