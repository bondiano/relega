---
title: "Voice AI Agents & Realtime Audio (`relega-voice`)"
description: "Build pure-Rust voice AI agents over Discord Voice (AEAD RTP + DAVE E2EE MLS) and WebRTC (str0m) with pure-Rust Opus, VAD, instant barge-in, STT/TTS pipelines, and OpenAI Realtime / Gemini Live tool execution."
sidebar:
  label: "Voice AI Pipeline"
---

[`relega-voice`](https://github.com/bondiano/relega/blob/main/crates/voice/README.md) provides audio, voice activity detection and the session pipeline via `relega` feature `voice`. Use `voice-providers` and `voice-realtime` for the examples below, or `voice-all` to include Opus, Discord and WebRTC as well. The Opus codec needs no `libopus-dev`. The HTTP and WebSocket clients use `native-tls`, which can require platform libraries.

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", features = ["voice-providers", "voice-realtime"] }
relega-storage = { git = "https://github.com/bondiano/relega.git" }
```

## 1. Architecture at a Glance

| Layer | Component | What it provides |
| --- | --- | --- |
| **Audio & Codecs** | `AudioFrame`, `AudioFormat`, `Pcm16Codec`, `OpusCodec` (`opus-pure`) | PCM16 frames, linear resampling (`48 kHz <-> 24 kHz / 16 kHz`), mono/stereo conversion, RIFF WAV encoding/decoding, and pure-Rust RFC 6716 Opus (`feature = "opus"`) |
| **VAD & Barge-In** | `VoiceActivityDetector`, `BargeInController` | RMS energy + zero-crossing-rate utterance segmentation with onset confirmation, hangover silence tail, and sub-frame playback interruption when the user speaks |
| **Transports** | `VoiceTransport`, `DiscordVoiceBridge`, `WebRtcVoiceBridge` (`str0m`) | Discord Voice UDP AEAD RTP + DAVE E2EE (`feature = "discord"`) and pure-Rust Sans-I/O WebRTC ICE/DTLS/SRTP (`feature = "webrtc"` via `str0m` + `rust-crypto`) |
| **Turn-Based Pipeline** | `VoiceAgentPipeline`, `SttProvider`, `TtsProvider` | `VAD -> STT (OpenAI Whisper / Deepgram) -> DurableAgentRunner -> TTS (OpenAI TTS / ElevenLabs) -> Playback` |
| **Bidirectional Realtime** | `OpenAiRealtimeClient`, `GeminiLiveClient` | Direct WebSocket PCM16 streaming wired to `relega_agent::ToolRegistry` and `BargeInController` (`response.cancel` / `interrupted`) |

## 2. Turn-Based Voice Agent (`STT -> DurableAgentRunner -> TTS`)

Use `VoiceAgentPipeline` when you want full `DurableAgentRunner` durability (ReAct loop, `StepJournal`, `GuardrailPipeline`, `MemoryStore`, HITL approvals, and OTel traces) behind a voice interface:

```rust
use std::sync::Arc;
use relega::agent::{DurableAgentRunner, LlmProvider};
use relega::omni::OmniKey;
use relega::voice::{
    OpenAiTts, OpenAiWhisperStt, VoiceAgentPipeline, VoiceError, VoicePipelineConfig,
    VoiceSessionStats, VoiceTransport,
};
use relega_storage::DurableHost;

async fn voice_session<P: LlmProvider + 'static, H: DurableHost + 'static>(
    runner: Arc<DurableAgentRunner<P, H>>,
    api_key: String,
    session_id: &str,
    actor_key: &OmniKey,
    transport: &mut impl VoiceTransport,
) -> Result<VoiceSessionStats, VoiceError> {
    let pipeline = VoiceAgentPipeline::new(
        VoicePipelineConfig::default(),
        runner,
        Arc::new(OpenAiWhisperStt::new(api_key.clone())),
        Arc::new(OpenAiTts::new(api_key)),
    );
    pipeline.run_session(session_id, actor_key, transport).await
}
```

`run_session` reads incoming frames and plays responses sequentially. For interruption during playback, detect `VadEvent::SpeechStart` in a concurrent input task and call `pipeline.barge_in().trigger_barge_in()`. The playback loop checks cancellation before sending each frame.

## 3. Low-Latency Realtime Voice (`OpenAiRealtimeClient` & `GeminiLiveClient`)

For sub-second speech-to-speech latency, connect directly to OpenAI Realtime or Gemini Live while still executing your actor's registered `relega_agent::ToolRegistry` tools:

```rust
use relega::agent::ToolRegistry;
use relega::omni::OmniKey;
use relega::voice::{
    AudioFrame, BargeInController, OpenAiRealtimeClient, OpenAiRealtimeConfig,
    RealtimeEvent, VoiceError, VoiceTransport,
};

async fn realtime_turn(
    api_key: String,
    model: &str,
    actor_key: OmniKey,
    tools: ToolRegistry,
    input: &[AudioFrame],
    output: &mut impl VoiceTransport,
) -> Result<(), VoiceError> {
    let cfg = OpenAiRealtimeConfig::new(api_key, model, actor_key);
    let mut client = OpenAiRealtimeClient::connect(cfg, tools, BargeInController::new()).await?;
    for frame in input {
        client.send_audio_frame(frame).await?;
    }
    client.commit_audio_and_respond().await?;
    while let Some(event) = client.next_event().await? {
        match event {
            RealtimeEvent::AudioDelta(frame) => output.send_frame(&frame).await?,
            RealtimeEvent::Error(message) => return Err(VoiceError::Provider(message)),
            RealtimeEvent::ResponseDone | RealtimeEvent::Interrupted => break,
            _ => {}
        }
    }
    Ok(())
}
```

## 4. Discord Voice & Browser WebRTC Bridges

- **`DiscordVoiceBridge`:** Chains `OpusCodec::discord_stereo()` (48 kHz stereo 20ms frames) -> optional `DaveMediaCipher` (DAVE E2EE) -> `UdpTransportCipher` (`aead_xchacha20_poly1305_rtpsize` / `aead_aes256_gcm_rtpsize`), plus 5-frame silence bursts on stop.
- **`WebRtcVoiceBridge`:** Pure-Rust Sans-I/O WebRTC peer powered by `str0m` (`rust-crypto`). Call `WebRtcVoiceBridge::new_answerer(local_addr, offer_sdp, OpusCodec::webrtc_mono()?, AudioFormat::WEBRTC_48K_MONO, now)` to answer a browser's SDP offer, pump UDP datagrams through `handle_datagram` / `poll_step`, and push synthesized replies via `write_audio_frame`.
