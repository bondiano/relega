---
title: "Voice AI Agents & Realtime Audio (`relega-voice`)"
description: "Build pure-Rust voice AI agents over Discord Voice (AEAD RTP + DAVE E2EE MLS) and WebRTC (str0m) with pure-Rust Opus, VAD, instant barge-in, STT/TTS pipelines, and OpenAI Realtime / Gemini Live tool execution."
sidebar:
  label: "Voice AI Pipeline"
---

[`relega-voice`](https://github.com/bondiano/relega/blob/main/crates/voice/README.md) (enabled via `relega` feature `voice` / `voice-all`) brings full-duplex **Voice AI agents** to Relega in **100% pure safe Rust** (`#![forbid(unsafe_code)]`, zero C/FFI, zero `libopus-dev` or OpenSSL build dependencies) sharing the exact same actor state, `ToolRegistry`, and durable `StepJournal` as text channels.

## 1. Architecture at a Glance

| Layer | Component | What it provides |
| --- | --- | --- |
| **Audio & Codecs** | `AudioFrame`, `AudioFormat`, `Pcm16Codec`, `OpusCodec` (`opus-pure`) | PCM16 frames, linear resampling (`48 kHz <-> 24 kHz / 16 kHz`), mono/stereo conversion, RIFF WAV encoding/decoding, and pure-Rust RFC 6716 Opus (`feature = "opus"`) |
| **VAD & Barge-In** | `VoiceActivityDetector`, `BargeInController` | RMS energy + zero-crossing-rate utterance segmentation with onset confirmation, hangover silence tail, and sub-frame playback interruption when the user speaks |
| **Transports** | `VoiceTransport`, `DiscordVoiceBridge`, `WebRtcVoiceBridge` (`str0m`) | Discord Voice UDP AEAD RTP + DAVE E2EE (`feature = "discord"`) and pure-Rust Sans-I/O WebRTC ICE/DTLS/SRTP (`feature = "webrtc"` via `str0m` + `rust-crypto`) |
| **Turn-Based Pipeline** | `VoiceAgentPipeline`, `SttProvider`, `TtsProvider` | `VAD -> STT (OpenAI Whisper / Deepgram) -> DurableAgentRunner -> TTS (OpenAI TTS / ElevenLabs) -> Playback` |
| **Bidirectional Realtime** | `OpenAiRealtimeClient`, `GeminiLiveClient` | Direct WebSocket PCM16 streaming wired to `relega_agent::ToolRegistry` and `BargeInController` (`response.cancel` / `interrupted`) |

## 2. Turn-Based Voice Agent (`STT -> DurableAgentRunner -> TTS`)

Use `VoiceAgentPipeline` when you want full `DurableAgentRunner` durability (ReAct loop, `StepJournal`, `GuardrailPipeline`, `AgentMemoryStore`, HITL approvals, and OTel traces) behind a voice interface:

```rust
use std::sync::Arc;
use relega::voice::{
    OpenAiTts, OpenAiWhisperStt, VoiceAgentPipeline, VoicePipelineConfig,
};

let pipeline = VoiceAgentPipeline::new(
    VoicePipelineConfig::default(),
    Arc::clone(&durable_runner),
    Arc::new(OpenAiWhisperStt::new(api_key.clone())),
    Arc::new(OpenAiTts::new(api_key)),
);

let stats = pipeline
    .run_session("voice-room-42", &actor_key, &mut transport)
    .await?;
```

When `VoiceActivityDetector` emits `VadEvent::SpeechStart` while TTS playback is streaming, `BargeInController::trigger_barge_in()` immediately halts outbound audio frames before the next 20ms packet is sent.

## 3. Low-Latency Realtime Voice (`OpenAiRealtimeClient` & `GeminiLiveClient`)

For sub-second speech-to-speech latency, connect directly to OpenAI Realtime or Gemini Live while still executing your actor's registered `relega_agent::ToolRegistry` tools:

```rust
use relega::voice::{
    BargeInController, OpenAiRealtimeClient, OpenAiRealtimeConfig, RealtimeEvent,
};

let cfg = OpenAiRealtimeConfig::new(api_key, "gpt-4o-realtime-preview", actor_key);
let mut client = OpenAiRealtimeClient::connect(cfg, tools, BargeInController::new()).await?;

while let Some(event) = client.next_event().await? {
    match event {
        RealtimeEvent::AudioDelta(frame) => {
            let udp_pkt = discord_bridge.seal_audio_frame(&frame)?;
            // Send udp_pkt over Discord UDP or WebRtcVoiceBridge::write_audio_frame(...)
        }
        RealtimeEvent::ToolCallExecuted { name, output, .. } => {
            tracing::info!(tool = %name, %output, "realtime tool executed");
        }
        RealtimeEvent::Interrupted => {
            // Barge-in already cancelled playback via BargeInController
        }
        _ => {}
    }
}
```

## 4. Discord Voice & Browser WebRTC Bridges

- **`DiscordVoiceBridge`:** Chains `OpusCodec::discord_stereo()` (48 kHz stereo 20ms frames) -> optional `DaveMediaCipher` (DAVE E2EE) -> `UdpTransportCipher` (`aead_xchacha20_poly1305_rtpsize` / `aead_aes256_gcm_rtpsize`), plus 5-frame silence bursts on stop.
- **`WebRtcVoiceBridge`:** Pure-Rust Sans-I/O WebRTC peer powered by `str0m` (`rust-crypto`). Call `WebRtcVoiceBridge::new_answerer(local_addr, offer_sdp, OpusCodec::webrtc_mono()?, AudioFormat::WEBRTC_48K_MONO, now)` to answer a browser's SDP offer, pump UDP datagrams through `handle_datagram` / `poll_step`, and push synthesized replies via `write_audio_frame`.
