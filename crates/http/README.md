# relega-http

[`relega-reqwest`](../reqwest/README.md) and [`relega-ureq`](../ureq/README.md) share the same [HTTP rules](src/lib.rs). Applications normally depend on their chosen adapter. For a custom transport, [`relega-client`](../client/README.md) alone is enough.

| Check | Behavior |
| --- | --- |
| `Config::validate` | Validates token, timeouts, and base URL. Allows HTTPS with a path prefix and HTTP on loopback. Rejects username, password, query, and fragment in the URL |
| `Endpoint::request` | Appends an ASCII alphanumeric method name and computes the request deadline. The returned URL contains the token and must be protected from logging |
| `Endpoint::file_request` | Builds a credential-bearing download URL from a relative Telegram file path. Rejects empty segments, `.`, `..`, query strings and fragments |
| `text_fields` | Validates part names, passes strings unquoted, and JSON-encodes arrays and objects. Files stay separate binary parts |
| `response` | Passes Telegram's `ok: false` envelope through to the client even on HTTP 4xx or 5xx. Any other body with a non-success status returns `TransportError::Status` |

Defaults are 10 seconds to connect and 30 seconds for the full exchange. For long-polling `getUpdates`, the automatic deadline is the greater of 30 seconds and Telegram's wait timeout plus 5 seconds. An explicit timeout below that margin fails before sending with `PollTimeout`. Adapters cap method responses at 16 MiB by default, including chunked transfers. File downloads use separate [stream and size limits](../client/README.md#files-albums-and-downloads).

`TransportError::is_transient` separates network failures, timeouts, and HTTP 408, 429, or 5xx from permanent errors. This flag guides backoff for reads. Only the [client retry policy](../client/README.md#retry) combines this transport information with the method classification. The HTTP adapters themselves do not replay POSTs after a disconnect.

Run checks with `cargo relega test http`. [ADR on HTTP adapters](../../docs/decisions/accepted/architecture/http-transports.md).
