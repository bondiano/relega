# `relega-discord-ratelimit`

Sans-I/O `#![no_std]` + `alloc` Discord REST API v10 rate limiter for Relega.

Implements Discord's per-route `(method, route_template, MajorParam) -> X-RateLimit-Bucket`
routing, 50 req/s global sliding window (with interaction-token exemption), `X-RateLimit-Scope`
(`user` / `global` / `shared`) `429 Retry-After` handling, and a 10,000/10min invalid-request
circuit breaker to prevent Cloudflare IP bans.
