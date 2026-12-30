# relega-slack

Native Slack adapter for Relega (`relega-omni`) supporting Web API (`chat.postMessage`, `chat.update`, `chat.postEphemeral`, `views.open`, `assistant.threads.setStatus`, private file download), Block Kit & Modal builders, HTTP Events API + Interactions (`X-Slack-Signature` constant-time HMAC-SHA256 verification), WebSocket Socket Mode (`apps.connections.open`), and `OmniChannelAdapter` integration with coalesced `chat.update` streaming and HITL approval cards.

## Features

- `client` (default): `ReqwestSlackTransport` over `reqwest` with configurable timeouts and `429 Retry-After` handling.
- `events` (default): Axum router for Slack Events API, Slash Commands, and Interactive Payloads with constant-time HMAC-SHA256 verification and replay-window protection.
- `socket-mode` (default): Slack Socket Mode WebSocket driver (`tokio-tungstenite`) with automatic envelope acknowledgment and reconnect backoff.
- `omni` (default): `SlackChannelAdapter` implementing `relega_omni::OmniChannelAdapter` (`ChannelId::SLACK`, `ChannelCapabilities::slack()`), Block Kit `OmniScreen` / HITL rendering, Modals, and coalesced `OmniReply::Stream` delivery.
