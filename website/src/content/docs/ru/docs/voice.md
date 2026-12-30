---
title: "Голосовые AI-агенты и Realtime-аудио (`relega-voice`)"
description: "Голосовые AI-агенты на чистом Rust поверх Discord Voice (AEAD RTP и DAVE E2EE MLS) и WebRTC (str0m): чистый Rust Opus, VAD, прерывание barge-in, пайплайн STT/TTS и OpenAI Realtime / Gemini Live."
sidebar:
  label: "Голосовой AI-пайплайн"
---

[`relega-voice`](https://github.com/bondiano/relega/blob/main/crates/voice/README.md) (подключается через фичи `voice` / `voice-all` корневого крейта `relega`) добавляет полнодуплексных **голосовых AI-агентов** на **чистом безопасном Rust** (`#![forbid(unsafe_code)]`, без C/FFI, `libopus-dev` и OpenSSL). Голосовая сессия разделяет то же состояние актора, `ToolRegistry` и журнал `StepJournal`, что и текстовые каналы.

## 1. Устройство пайплайна

| Слой | Компоненты | Что даёт |
| --- | --- | --- |
| **Аудио и кодеки** | `AudioFrame`, `AudioFormat`, `Pcm16Codec`, `OpusCodec` (`opus-pure`) | Кадры PCM16, ресемплинг (`48 кГц <-> 24 кГц / 16 кГц`), конвертация mono/stereo, RIFF WAV и кодек RFC 6716 Opus на чистом Rust (`feature = "opus"`) |
| **VAD и Barge-In** | `VoiceActivityDetector`, `BargeInController` | Детектор речи по RMS-энергии и частоте пересечений нуля (ZCR) с подтверждением начала фразы, хвостом тишины и мгновенной остановкой озвучки при перебивании |
| **Транспорты** | `VoiceTransport`, `DiscordVoiceBridge`, `WebRtcVoiceBridge` (`str0m`) | Discord Voice UDP AEAD RTP + DAVE E2EE (`feature = "discord"`) и браузерный WebRTC ICE/DTLS/SRTP на Sans-I/O `str0m` с `rust-crypto` (`feature = "webrtc"`) |
| **Пошаговый пайплайн** | `VoiceAgentPipeline`, `SttProvider`, `TtsProvider` | Цепочка `VAD -> STT (OpenAI Whisper / Deepgram) -> DurableAgentRunner -> TTS (OpenAI TTS / ElevenLabs) -> воспроизведение` |
| **Двусторонний Realtime** | `OpenAiRealtimeClient`, `GeminiLiveClient` | Потоковый PCM16 по WebSocket с автоматическим вызовом инструментов из `relega_agent::ToolRegistry` и обработкой barge-in (`response.cancel` / `interrupted`) |

## 2. Пошаговый голосовой агент (`STT -> DurableAgentRunner -> TTS`)

`VoiceAgentPipeline` сохраняет полную надёжность `DurableAgentRunner` (цикл ReAct, `StepJournal`, `GuardrailPipeline`, `AgentMemoryStore`, подтверждения HITL и трассировку OTel) поверх голосового канала:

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

Если `VoiceActivityDetector` фиксирует `VadEvent::SpeechStart` во время озвучки ответа, `BargeInController::trigger_barge_in()` останавливает отправку следующих 20-миллисекундных кадров без ожидания конца фразы.

## 3. Стриминг с минимальной задержкой (`OpenAiRealtimeClient` и `GeminiLiveClient`)

Для голосовых диалогов с минимальной задержкой подключайтесь напрямую к OpenAI Realtime или Gemini Live. Клиенты сами передают схемы `ToolRegistry`, исполняют вызовы функций и возвращают результат модели:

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
            // Отправка udp_pkt через Discord UDP или WebRtcVoiceBridge::write_audio_frame(...)
        }
        RealtimeEvent::ToolCallExecuted { name, output, .. } => {
            tracing::info!(tool = %name, %output, "realtime tool executed");
        }
        RealtimeEvent::Interrupted => {
            // Barge-in уже остановил текущее воспроизведение через BargeInController
        }
        _ => {}
    }
}
```

## 4. Мосты для Discord Voice и браузерного WebRTC

- **`DiscordVoiceBridge`:** связывает `OpusCodec::discord_stereo()` (48 кГц стерео, кадры по 20 мс), опциональный `DaveMediaCipher` (сквозное шифрование DAVE E2EE) и `UdpTransportCipher` (`aead_xchacha20_poly1305_rtpsize` / `aead_aes256_gcm_rtpsize`), а при остановке формирует серию из 5 кадров тишины.
- **`WebRtcVoiceBridge`:** Sans-I/O WebRTC-пир на базе `str0m` (`rust-crypto`). Вызов `WebRtcVoiceBridge::new_answerer(local_addr, offer_sdp, OpusCodec::webrtc_mono()?, AudioFormat::WEBRTC_48K_MONO, now)` формирует SDP-ответ для браузера, `handle_datagram` и `poll_step` прокачивают UDP-пакеты, а `write_audio_frame` отправляет синтезированную речь.
