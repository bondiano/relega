//! Pure-Rust Voice AI audio pipeline for Relega durable agents.
//!
//! Combines PCM16 / pure-Rust RFC 6716 Opus audio framing, energy + ZCR Voice Activity
//! Detection (VAD), instant barge-in playback cancellation, Discord Voice (AEAD RTP +
//! DAVE E2EE) and pure-Rust WebRTC (`str0m`) transport bridges, turn-based STT ->
//! [`relega_agent::DurableAgentRunner`] -> TTS pipelines, and bidirectional
//! `OpenAI` Realtime / Gemini Live WebSocket sessions sharing the actor's tool registry.

pub mod audio;
pub mod pipeline;
#[cfg(feature = "realtime")]
pub mod realtime;
pub mod transport;
pub mod vad;

use thiserror::Error;

/// Errors surfaced across voice codecs, transports, STT/TTS providers, and Realtime sessions.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum VoiceError {
    /// Invalid audio frame parameters (for example zero sample rate, unsupported channels, or odd byte length).
    #[error("invalid audio format: {0}")]
    InvalidAudio(String),
    /// Codec encoding or decoding failure.
    #[error("audio codec error: {0}")]
    Codec(String),
    /// Transport I/O, RTP/AEAD, DAVE E2EE, or WebRTC negotiation failure.
    #[error("voice transport error: {0}")]
    Transport(String),
    /// HTTP STT/TTS or WebSocket Realtime provider error.
    #[error("voice provider error: {0}")]
    Provider(String),
    /// Underlying durable agent execution error.
    #[error("agent error: {0}")]
    Agent(#[from] relega_agent::AgentError),
    /// Serialization or JSON decoding error.
    #[error("serialization error: {0}")]
    Serialization(String),
}

#[cfg(feature = "opus")]
pub use audio::OpusCodec;
pub use audio::{
    AudioCodec, AudioFormat, AudioFrame, Pcm16Codec, decode_base64, decode_wav_pcm16,
    encode_base64, encode_wav_pcm16,
};
#[cfg(feature = "providers")]
pub use pipeline::{DeepgramStt, ElevenLabsTts, OpenAiTts, OpenAiWhisperStt};
pub use pipeline::{
    SttProvider, Transcript, TtsProvider, VoiceAgentPipeline, VoicePipelineConfig,
    VoiceSessionStats, VoiceTurnResult,
};
#[cfg(feature = "realtime")]
pub use realtime::{
    GeminiLiveClient, GeminiLiveConfig, OpenAiRealtimeClient, OpenAiRealtimeConfig, RealtimeEvent,
};
#[cfg(feature = "discord")]
pub use transport::DiscordVoiceBridge;
pub use transport::{InMemoryVoiceEndpoint, InMemoryVoiceTransport, VoiceTransport};
#[cfg(feature = "webrtc")]
pub use transport::{WebRtcPollStep, WebRtcVoiceBridge};
pub use vad::{BargeInController, PlaybackGuard, VadConfig, VadEvent, VoiceActivityDetector};
