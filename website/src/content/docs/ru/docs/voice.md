---
title: "Голосовые AI-агенты и Realtime-аудио (`relega-voice`)"
description: "Голосовые AI-агенты на чистом Rust поверх Discord Voice (AEAD RTP и DAVE E2EE MLS) и WebRTC (str0m): чистый Rust Opus, VAD, прерывание barge-in, пайплайн STT/TTS и OpenAI Realtime / Gemini Live."
sidebar:
  label: "Голосовой AI-пайплайн"
---

[`relega-voice`](https://github.com/bondiano/relega/blob/main/crates/voice/README.md) предоставляет обработку аудио, детектор речи и голосовые сессии через фичу `voice` в `relega`. Для примеров ниже включите `voice-providers` и `voice-realtime`. Фича `voice-all` дополнительно включает Opus, Discord и WebRTC. Кодек Opus работает без `libopus-dev`. HTTP- и WebSocket-клиенты используют `native-tls`, для которого могут понадобиться системные библиотеки.

```toml
[dependencies]
relega = { git = "https://github.com/bondiano/relega.git", features = ["voice-providers", "voice-realtime"] }
relega-storage = { git = "https://github.com/bondiano/relega.git" }
```

## 1. Устройство пайплайна

| Слой | Компоненты | Что даёт |
| --- | --- | --- |
| **Аудио и кодеки** | `AudioFrame`, `AudioFormat`, `Pcm16Codec`, `OpusCodec` (`opus-pure`) | Кадры PCM16, ресемплинг (`48 кГц <-> 24 кГц / 16 кГц`), конвертация mono/stereo, RIFF WAV и кодек RFC 6716 Opus на чистом Rust (`feature = "opus"`) |
| **VAD и Barge-In** | `VoiceActivityDetector`, `BargeInController` | Детектор речи по RMS-энергии и частоте пересечений нуля (ZCR) с подтверждением начала фразы, хвостом тишины и мгновенной остановкой озвучки при перебивании |
| **Транспорты** | `VoiceTransport`, `DiscordVoiceBridge`, `WebRtcVoiceBridge` (`str0m`) | Discord Voice UDP AEAD RTP + DAVE E2EE (`feature = "discord"`) и браузерный WebRTC ICE/DTLS/SRTP на Sans-I/O `str0m` с `rust-crypto` (`feature = "webrtc"`) |
| **Пошаговый пайплайн** | `VoiceAgentPipeline`, `SttProvider`, `TtsProvider` | Цепочка `VAD -> STT (OpenAI Whisper / Deepgram) -> DurableAgentRunner -> TTS (OpenAI TTS / ElevenLabs) -> воспроизведение` |
| **Двусторонний Realtime** | `OpenAiRealtimeClient`, `GeminiLiveClient` | Потоковый PCM16 по WebSocket с автоматическим вызовом инструментов из `relega_agent::ToolRegistry` и обработкой прерываний через `BargeInController` (`response.cancel` / `interrupted`) |

## 2. Пошаговый голосовой агент (`STT -> DurableAgentRunner -> TTS`)

`VoiceAgentPipeline` сохраняет полную надёжность `DurableAgentRunner` (цикл ReAct, `StepJournal`, `GuardrailPipeline`, `MemoryStore`, подтверждения HITL и трассировку OTel) поверх голосового канала:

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

`run_session` читает входящие кадры и воспроизводит ответ последовательно. Чтобы прервать воспроизведение, отслеживайте `VadEvent::SpeechStart` в параллельной задаче чтения и вызывайте `pipeline.barge_in().trigger_barge_in()`. Цикл воспроизведения проверяет отмену перед отправкой каждого кадра.

## 3. Стриминг с минимальной задержкой (`OpenAiRealtimeClient` и `GeminiLiveClient`)

Для голосовых диалогов с минимальной задержкой подключайтесь напрямую к OpenAI Realtime или Gemini Live. Клиенты сами передают схемы `ToolRegistry`, исполняют вызовы функций и возвращают результат модели:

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

## 4. Мосты для Discord Voice и браузерного WebRTC

- **`DiscordVoiceBridge`:** связывает `OpusCodec::discord_stereo()` (48 кГц стерео, кадры по 20 мс), опциональный `DaveMediaCipher` (сквозное шифрование DAVE E2EE) и `UdpTransportCipher` (`aead_xchacha20_poly1305_rtpsize` / `aead_aes256_gcm_rtpsize`), а при остановке формирует серию из 5 кадров тишины.
- **`WebRtcVoiceBridge`:** Sans-I/O WebRTC-пир на базе `str0m` (`rust-crypto`). Вызов `WebRtcVoiceBridge::new_answerer(local_addr, offer_sdp, OpusCodec::webrtc_mono()?, AudioFormat::WEBRTC_48K_MONO, now)` формирует SDP-ответ для браузера, `handle_datagram` и `poll_step` прокачивают UDP-пакеты, а `write_audio_frame` отправляет синтезированную речь.
