# `relega-voice`

Pure-Rust Voice AI audio pipeline for Relega durable agents (`#![forbid(unsafe_code)]`, zero C/FFI):

- **Audio & Codecs (`audio`):** PCM16 frame buffers, WAV RIFF encoder/decoder, linear resampler (`48 kHz <-> 24 kHz / 16 kHz`), mono/stereo conversion, `Pcm16Codec`, and pure-Rust RFC 6716 `OpusCodec` (`feature = "opus"`, backed by `opus-pure`).
- **VAD & Barge-In (`vad`):** energy + zero-crossing-rate `VoiceActivityDetector` and `BargeInController` for sub-frame cancellation of active TTS/Realtime audio playback when the user starts speaking.
- **Transports (`transport`):** pluggable `VoiceTransport` trait, `DiscordVoiceBridge` over `relega-discord-voice` (AEAD RTP + DAVE E2EE), and `WebRtcVoiceBridge` over pure-Rust Sans-I/O `str0m` (`rust-crypto`).
- **Turn-Based Voice Agents (`pipeline`):** `SttProvider` (`OpenAiWhisperStt`, `DeepgramStt`) -> `DurableAgentRunner` (shared actor state, `StepJournal`, `ToolRegistry`, guardrails, memory) -> `TtsProvider` (`OpenAiTts`, `ElevenLabsTts`).
- **Bidirectional Realtime Voice (`realtime`):** `OpenAiRealtimeClient` and `GeminiLiveClient` WebSocket PCM16 streaming clients wired directly to `relega_agent::ToolRegistry` and `BargeInController`.
