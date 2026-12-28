# `relega-discord-reqwest`

Asynchronous Tokio + `reqwest` transport for `relega-discord-client`, automatically wired to
the Sans-I/O `relega-discord-ratelimit` bucket scheduler, global 50 req/s limiter, `429 Retry-After`
backoff, and 10k/10min invalid-request circuit breaker.
