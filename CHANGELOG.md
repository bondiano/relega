# Changelog

All notable changes to the Relega workspace are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and all publishable workspace crates follow a lockstep version (`0.2.0`).

## [0.2.0] - 2026-12-30

### Added

#### Durable AI Agents (`relega-agent`, `relega-testing`, `relega-observer`)
- **Real SSE streaming & native LLM providers:** Streaming SSE parser in `OpenAiCompatProvider::stream_complete`, native Anthropic Messages API (`AnthropicProvider`), and native Google Gemini (`GeminiProvider`), wired into `DurableAgentRunner` with coalesced `OmniReply::Stream` delivery (Telegram `sendMessageDraft`, Discord edit-streaming, and WebSocket chunks).
- **Persistent hybrid long-term memory:** `AgentMemoryStore` trait with durable `SqliteMemoryStore` (SQLite FTS5 BM25 + optional cosine embeddings) in `relega-sqlite` and `PostgresMemoryStore` (`tsvector` + optional `pgvector` embeddings) in `relega-postgres`.
- **Structured output, guardrails & multi-agent handoffs:** Typed `T: Deserialize + JsonSchema` structured output with automatic schema-guided retries; composable input/output guardrail pipeline (PII redaction, prompt-injection detection, and tool-policy gates); typed supervisor/sub-agent handoff and delegation over actor mailboxes and durable outbox.
- **Agent Evals & Time-Travel Replay:** Deterministic trajectory evaluation datasets (`EvalRunner`, tool-call assertions, optional LLM-as-judge) in `relega-testing`, plus `StepJournal` fork/replay from any recorded step exposed through `relega-inspect` and `relega-observer` (`7:Agents`).

#### Ecosystem Protocols 2026 (`relega-mcp`, `relega-agent`, `relega-a2a`)
- **Complete MCP 2025-11-25 specification:** Bidirectional client and server support for Tools, Resources (templates & subscriptions), Prompts, Sampling (`sampling/createMessage`), Elicitation (bridged directly to Relega HITL / `relega_ask_human`), and OAuth 2.1 (`PKCE` + Protected Resource Metadata).
- **AG-UI SSE adapter:** Built-in AG-UI protocol adapter (`agui` feature on `relega-agent` / `relega`) so React, Next.js, and CopilotKit frontends connect directly to durable Relega agents over SSE.
- **A2A (Agent-to-Agent) protocol (`relega-a2a`):** Agent Card discovery (`/.well-known/agent.json`), JSON-RPC 2.0 + SSE task server (`A2aServer`) publishing Relega actors to A2A networks, and `A2aClient` for calling external A2A agents as typed tools.

#### Pure-Rust Voice AI Pipeline (`relega-voice`)
- **Zero-C/FFI audio & codecs:** PCM16 `AudioFrame` / `AudioFormat`, linear resampler, RIFF WAV codec, pure-Rust RFC 6716 Opus (`opus-pure`), and RMS+ZCR `VoiceActivityDetector` + `BargeInController`.
- **Real-time transports:** `DiscordVoiceBridge` over AEAD RTP + DAVE MLS E2EE (`relega-discord-voice`) and pure-Rust Sans-I/O WebRTC (`str0m`) via `WebRtcVoiceBridge` (SDP offer/answer, ICE/DTLS/SRTP).
- **Voice pipelines & Realtime/Live APIs:** Turn-based STT (`OpenAiWhisperStt`, `DeepgramStt`) + `DurableAgentRunner` + TTS (`OpenAiTts`, `ElevenLabsTts`) pipeline alongside direct WebSocket PCM16 streaming clients (`OpenAiRealtimeClient`, `GeminiLiveClient`).

#### Storage, Discord DX, CLI & Benchmarks
- **Redis & Valkey full `DurableHost` parity (`relega-redis`):** Atomic Lua 5.1 durable turn admission, outbox, schedules, and deduplication verified against live Redis 7.4 and Valkey 8.
- **Discord hybrid commands & migration guides (`relega-discord`):** `DiscordRouter::hybrid` / `HybridCtx` supporting both `/slash` interactions and `!prefix` commands (with privileged `MESSAGE_CONTENT` intent checks), plus bilingual EN/RU migration guides from `serenity` / `poise` and `discord.js`.
- **Standalone scaffolding CLI (`relega-cli`, binary `relega`):** `relega new <name> --template telegram|discord|omni|agent --storage memory|sqlite|postgres|redis --ci` and `relega doctor`.
- **Reproducible 6-framework benchmarks (`benchmarks/compare/`):** Loopback comparison harness pitting `relega` against `teloxide`, `telers`, `paperplane-tg`, `grammY` (Bun), and `aiogram` (Python) over `relega-bench mock`, plus `S1..S6` isolation, backpressure, priority-lane, and SQLite durability scenarios.
- **Bilingual Starlight documentation & LSP symbol hover:** Complete EN/RU guides covering Wave 4 (`agents`, `mcp`, `protocols`, `voice`, `otel`, `benchmarks`, `migration-from-serenity`, `migration-from-discordjs`), updated `README.md` and `llms.txt`.

### Changed
- Synchronized all 43 publishable workspace crates to `0.2.0` and added topological release automation (`scripts/publish.sh` and `.github/workflows/release.yml`).
- Updated workspace dependencies (`sha2` 0.11, `chacha20poly1305` 0.11, `toml` 1.2, `tokio-tungstenite` 0.30, `metrics` 0.25) and GitHub Pages Actions (`configure-pages@v6`, `upload-pages-artifact@v5`, `deploy-pages@v5`).
- Restored MSRV `1.94.0` workspace lock compatibility (`relega-inspect-wire` `default-features = false`).

## [0.1.0] - 2026-12-25

### Added
- Initial release of Relega: `#![no_std]` actor core (`relega-core`), Telegram Bot API 10.5 stack, native Discord API v10 stack (Gateway v10, Components V2, Modals V2, Voice DAVE MLS, Lavalink v4, Activities), Omni-Channel runtime (`relega-omni`), persistent flows & live-message dialogs (`relega-flow`), i18n (`relega-i18n`), SQLite/PostgreSQL/Redis storage, ESP32 device crate (`relega-device`), replicated TCP+mTLS Paxos cluster (`relega-cluster` / `relega-cluster-net`), and `relega-observer` TUI/WASM dashboard.
