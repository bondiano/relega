# Security Policy

## Supported Versions

| Version | Supported |
| --- | --- |
| `0.1.x` | Yes |

## Reporting a Vulnerability

Please report security vulnerabilities privately using [GitHub Security Advisories](https://github.com/bondiano/relega/security/advisories/new) rather than opening a public issue.

Include:
- Affected crate(s) and version(s)
- Minimal reproduction steps or proof of concept
- Expected vs. actual behavior and impact

## Security Posture

- All workspace crates enforce `#![forbid(unsafe_code)]`.
- Dependencies are audited in CI via `cargo-deny` (`deny.toml`).
- Telegram Mini App `InitData` verification (`relega-telegram-webapp`), Discord Ed25519 signature verification (`relega-axum`), and cluster mTLS (`relega-cluster-net`) are treated as security-critical boundaries.
