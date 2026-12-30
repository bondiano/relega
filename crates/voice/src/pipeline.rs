//! Turn-based Voice AI pipeline: `VAD + Barge-In -> STT -> DurableAgentRunner -> TTS`.
//!
//! Includes HTTP adapters for `OpenAI` Whisper, Deepgram, `OpenAI` TTS, and `ElevenLabs`
//! behind `feature = "providers"`, plus pluggable [`SttProvider`] and [`TtsProvider`] traits.

use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use relega_agent::{
    AgentTurnOutcome, DurableAgentRunner, HttpResilienceConfig, LlmProvider,
    is_retryable_http_status, parse_retry_after,
};
use relega_omni::{ChannelPeer, OmniKey};
use relega_storage::DurableHost;
#[cfg(feature = "providers")]
use reqwest::multipart::{Form, Part};
#[cfg(feature = "providers")]
use reqwest::{Client, RequestBuilder};
#[cfg(feature = "providers")]
use secrecy::{ExposeSecret as _, SecretString};
#[cfg(feature = "providers")]
use serde_json::{Value, json};
#[cfg(feature = "providers")]
use tokio::time::sleep;
#[cfg(feature = "providers")]
use tracing::warn;

use crate::VoiceError;
use crate::audio::{AudioFormat, AudioFrame, encode_wav_pcm16};
use crate::transport::VoiceTransport;
use crate::vad::{BargeInController, VadConfig, VadEvent, VoiceActivityDetector};

/// Boxed `Send` future returned by STT and TTS provider traits.
pub type ProviderFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Speech-to-text recognition result.
#[derive(Clone, Debug, PartialEq)]
pub struct Transcript {
    /// Recognized text transcript.
    pub text: String,
    /// Optional BCP-47 language tag reported by the recognizer.
    pub language: Option<String>,
    /// Optional confidence score in `[0.0, 1.0]`.
    pub confidence: Option<f32>,
}

/// Pluggable Speech-to-Text (STT) provider accepting RIFF PCM16 WAV bytes.
pub trait SttProvider: Send + Sync {
    /// Transcribe a WAV audio clip into text.
    fn transcribe<'a>(
        &'a self,
        wav_bytes: &'a [u8],
        language: Option<&'a str>,
    ) -> ProviderFuture<'a, Result<Transcript, VoiceError>>;
}

/// Pluggable Text-to-Speech (TTS) provider returning PCM16 [`AudioFrame`]s in `format`.
pub trait TtsProvider: Send + Sync {
    /// Synthesize `text` into 20ms PCM16 [`AudioFrame`]s matching `format`.
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        format: AudioFormat,
    ) -> ProviderFuture<'a, Result<Vec<AudioFrame>, VoiceError>>;
}

#[cfg(feature = "providers")]
fn build_voice_http_client(resilience: &HttpResilienceConfig) -> Client {
    Client::builder()
        .connect_timeout(resilience.connect_timeout)
        .timeout(resilience.request_timeout)
        .build()
        .unwrap_or_else(|_| Client::new())
}

#[cfg(feature = "providers")]
async fn send_voice_http_with_retry<F>(
    provider_label: &str,
    resilience: &HttpResilienceConfig,
    mut build_req: F,
) -> Result<Vec<u8>, VoiceError>
where
    F: FnMut() -> Result<RequestBuilder, VoiceError>,
{
    let mut attempt = 0_u32;
    loop {
        let req = build_req()?;
        match req.send().await {
            Ok(resp) => {
                let status = resp.status();
                let status_u16 = status.as_u16();
                let retry_after = resp
                    .headers()
                    .get("retry-after")
                    .and_then(|v| v.to_str().ok())
                    .and_then(parse_retry_after);
                let body = resp.bytes().await.map_err(|e| {
                    VoiceError::Provider(format!("{provider_label} body read failed: {e}"))
                })?;
                if status.is_success() {
                    return Ok(body.to_vec());
                }
                if attempt < resilience.max_retries && is_retryable_http_status(status_u16) {
                    let delay = resilience.backoff_delay(attempt, retry_after);
                    warn!(
                        provider = provider_label,
                        status = status_u16,
                        attempt = attempt + 1,
                        delay_ms = delay.as_millis(),
                        "retrying transient voice provider HTTP error"
                    );
                    attempt += 1;
                    sleep(delay).await;
                    continue;
                }
                return Err(VoiceError::Provider(format!(
                    "{provider_label} HTTP {status}: {}",
                    String::from_utf8_lossy(&body)
                )));
            }
            Err(err) => {
                if attempt < resilience.max_retries {
                    let delay = resilience.backoff_delay(attempt, None);
                    warn!(
                        provider = provider_label,
                        attempt = attempt + 1,
                        delay_ms = delay.as_millis(),
                        error = %err,
                        "retrying transient voice provider transport error"
                    );
                    attempt += 1;
                    sleep(delay).await;
                    continue;
                }
                return Err(VoiceError::Provider(format!(
                    "{provider_label} request failed: {err}"
                )));
            }
        }
    }
}

/// `OpenAI` Whisper / `gpt-4o-transcribe` multipart HTTP STT provider.
#[cfg(feature = "providers")]
#[derive(Clone)]
pub struct OpenAiWhisperStt {
    client: Client,
    resilience: HttpResilienceConfig,
    base_url: String,
    api_key: SecretString,
    model: String,
}

#[cfg(feature = "providers")]
impl OpenAiWhisperStt {
    /// Construct an `OpenAI` Whisper STT client targeting `https://api.openai.com` with default
    /// [`HttpResilienceConfig`].
    #[must_use]
    pub fn new(api_key: impl Into<SecretString>) -> Self {
        let resilience = HttpResilienceConfig::default();
        Self {
            client: build_voice_http_client(&resilience),
            resilience,
            base_url: String::from("https://api.openai.com"),
            api_key: api_key.into(),
            model: String::from("whisper-1"),
        }
    }

    /// Override HTTP connect/request timeouts and retry policy.
    #[must_use]
    pub fn with_resilience(mut self, resilience: HttpResilienceConfig) -> Self {
        self.client = build_voice_http_client(&resilience);
        self.resilience = resilience;
        self
    }

    /// Override the base URL (for example an OpenAI-compatible proxy or local mock server).
    #[must_use]
    pub fn with_base_url(mut self, url: impl Into<String>) -> Self {
        url.into()
            .trim_end_matches('/')
            .clone_into(&mut self.base_url);
        self
    }

    /// Override the transcription model (for example `"gpt-4o-mini-transcribe"`).
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }
}

#[cfg(feature = "providers")]
impl SttProvider for OpenAiWhisperStt {
    fn transcribe<'a>(
        &'a self,
        wav_bytes: &'a [u8],
        language: Option<&'a str>,
    ) -> ProviderFuture<'a, Result<Transcript, VoiceError>> {
        let wav = wav_bytes.to_vec();
        let lang = language.map(str::to_owned);
        Box::pin(async move {
            let url = format!("{}/v1/audio/transcriptions", self.base_url);
            let body = send_voice_http_with_retry("OpenAI STT", &self.resilience, || {
                let file_part = Part::bytes(wav.clone())
                    .file_name("utterance.wav")
                    .mime_str("audio/wav")
                    .map_err(|e| VoiceError::Provider(format!("invalid multipart mime: {e}")))?;
                let mut form = Form::new()
                    .text("model", self.model.clone())
                    .part("file", file_part);
                if let Some(ref l) = lang {
                    form = form.text("language", l.clone());
                }
                Ok(self
                    .client
                    .post(&url)
                    .bearer_auth(self.api_key.expose_secret())
                    .multipart(form))
            })
            .await?;
            let v: Value = serde_json::from_slice(&body)
                .map_err(|e| VoiceError::Serialization(e.to_string()))?;
            let text = v
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_owned();
            Ok(Transcript {
                text,
                language: lang,
                confidence: None,
            })
        })
    }
}

/// Deepgram Nova HTTP STT provider (`POST /v1/listen`).
#[cfg(feature = "providers")]
#[derive(Clone)]
pub struct DeepgramStt {
    client: Client,
    resilience: HttpResilienceConfig,
    base_url: String,
    api_key: SecretString,
    model: String,
}

#[cfg(feature = "providers")]
impl DeepgramStt {
    /// Construct a Deepgram STT client targeting `https://api.deepgram.com` with default
    /// [`HttpResilienceConfig`].
    #[must_use]
    pub fn new(api_key: impl Into<SecretString>) -> Self {
        let resilience = HttpResilienceConfig::default();
        Self {
            client: build_voice_http_client(&resilience),
            resilience,
            base_url: String::from("https://api.deepgram.com"),
            api_key: api_key.into(),
            model: String::from("nova-3"),
        }
    }

    /// Override HTTP connect/request timeouts and retry policy.
    #[must_use]
    pub fn with_resilience(mut self, resilience: HttpResilienceConfig) -> Self {
        self.client = build_voice_http_client(&resilience);
        self.resilience = resilience;
        self
    }

    /// Override the base URL (for example a self-hosted Deepgram endpoint or local test mock).
    #[must_use]
    pub fn with_base_url(mut self, url: impl Into<String>) -> Self {
        url.into()
            .trim_end_matches('/')
            .clone_into(&mut self.base_url);
        self
    }

    /// Override the Deepgram model name.
    #[must_use]
    pub fn with_model(mut self, model: impl Into<String>) -> Self {
        self.model = model.into();
        self
    }
}

#[cfg(feature = "providers")]
impl SttProvider for DeepgramStt {
    fn transcribe<'a>(
        &'a self,
        wav_bytes: &'a [u8],
        language: Option<&'a str>,
    ) -> ProviderFuture<'a, Result<Transcript, VoiceError>> {
        let wav = wav_bytes.to_vec();
        let lang = language.map(str::to_owned);
        Box::pin(async move {
            let mut url = format!("{}/v1/listen?model={}", self.base_url, self.model);
            if let Some(ref l) = lang {
                url.push_str("&language=");
                url.push_str(l);
            }
            let body = send_voice_http_with_retry("Deepgram STT", &self.resilience, || {
                Ok(self
                    .client
                    .post(&url)
                    .header(
                        "Authorization",
                        format!("Token {}", self.api_key.expose_secret()),
                    )
                    .header("Content-Type", "audio/wav")
                    .body(wav.clone()))
            })
            .await?;
            let v: Value = serde_json::from_slice(&body)
                .map_err(|e| VoiceError::Serialization(e.to_string()))?;
            let alt = &v["results"]["channels"][0]["alternatives"][0];
            let text = alt["transcript"].as_str().unwrap_or("").trim().to_owned();
            #[expect(
                clippy::cast_possible_truncation,
                reason = "Deepgram confidence score is in [0.0, 1.0]"
            )]
            let confidence = alt["confidence"].as_f64().map(|c| c as f32);
            Ok(Transcript {
                text,
                language: lang,
                confidence,
            })
        })
    }
}

/// `OpenAI` TTS HTTP provider (`POST /v1/audio/speech`, returning 24 kHz mono PCM16 resampled to `format`).
#[cfg(feature = "providers")]
#[derive(Clone)]
pub struct OpenAiTts {
    client: Client,
    resilience: HttpResilienceConfig,
    base_url: String,
    api_key: SecretString,
    model: String,
    voice: String,
}

#[cfg(feature = "providers")]
impl OpenAiTts {
    /// Construct an `OpenAI` TTS client (`gpt-4o-mini-tts` / `alloy`) with default
    /// [`HttpResilienceConfig`].
    #[must_use]
    pub fn new(api_key: impl Into<SecretString>) -> Self {
        let resilience = HttpResilienceConfig::default();
        Self {
            client: build_voice_http_client(&resilience),
            resilience,
            base_url: String::from("https://api.openai.com"),
            api_key: api_key.into(),
            model: String::from("gpt-4o-mini-tts"),
            voice: String::from("alloy"),
        }
    }

    /// Override HTTP connect/request timeouts and retry policy.
    #[must_use]
    pub fn with_resilience(mut self, resilience: HttpResilienceConfig) -> Self {
        self.client = build_voice_http_client(&resilience);
        self.resilience = resilience;
        self
    }

    /// Override base URL (for example a local mock server).
    #[must_use]
    pub fn with_base_url(mut self, url: impl Into<String>) -> Self {
        url.into()
            .trim_end_matches('/')
            .clone_into(&mut self.base_url);
        self
    }

    /// Override the TTS model and voice name.
    #[must_use]
    pub fn with_voice(mut self, model: impl Into<String>, voice: impl Into<String>) -> Self {
        self.model = model.into();
        self.voice = voice.into();
        self
    }
}

#[cfg(feature = "providers")]
impl TtsProvider for OpenAiTts {
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        format: AudioFormat,
    ) -> ProviderFuture<'a, Result<Vec<AudioFrame>, VoiceError>> {
        let input = text.to_owned();
        Box::pin(async move {
            let payload = serde_json::to_vec(&json!({
                "model": self.model,
                "voice": self.voice,
                "input": input,
                "response_format": "pcm",
            }))
            .map_err(|e| VoiceError::Serialization(e.to_string()))?;
            let url = format!("{}/v1/audio/speech", self.base_url);
            let body = send_voice_http_with_retry("OpenAI TTS", &self.resilience, || {
                Ok(self
                    .client
                    .post(&url)
                    .bearer_auth(self.api_key.expose_secret())
                    .header("Content-Type", "application/json")
                    .body(payload.clone()))
            })
            .await?;
            let raw = AudioFrame::from_le_bytes(&body, AudioFormat::OPENAI_24K_MONO, 0)?;
            let converted = raw.convert(format)?;
            Ok(converted.chunk_20ms())
        })
    }
}

/// `ElevenLabs` TTS HTTP provider (`POST /v1/text-to-speech/{voice_id}?output_format=pcm_24000`).
#[cfg(feature = "providers")]
#[derive(Clone)]
pub struct ElevenLabsTts {
    client: Client,
    resilience: HttpResilienceConfig,
    base_url: String,
    api_key: SecretString,
    voice_id: String,
    model_id: String,
}

#[cfg(feature = "providers")]
impl ElevenLabsTts {
    /// Construct an `ElevenLabs` TTS client with default [`HttpResilienceConfig`].
    #[must_use]
    pub fn new(api_key: impl Into<SecretString>, voice_id: impl Into<String>) -> Self {
        let resilience = HttpResilienceConfig::default();
        Self {
            client: build_voice_http_client(&resilience),
            resilience,
            base_url: String::from("https://api.elevenlabs.io"),
            api_key: api_key.into(),
            voice_id: voice_id.into(),
            model_id: String::from("eleven_flash_v2_5"),
        }
    }

    /// Override HTTP connect/request timeouts and retry policy.
    #[must_use]
    pub fn with_resilience(mut self, resilience: HttpResilienceConfig) -> Self {
        self.client = build_voice_http_client(&resilience);
        self.resilience = resilience;
        self
    }

    /// Override base URL (for example a local mock server).
    #[must_use]
    pub fn with_base_url(mut self, url: impl Into<String>) -> Self {
        url.into()
            .trim_end_matches('/')
            .clone_into(&mut self.base_url);
        self
    }

    /// Override `ElevenLabs` `model_id`.
    #[must_use]
    pub fn with_model_id(mut self, model_id: impl Into<String>) -> Self {
        self.model_id = model_id.into();
        self
    }
}

#[cfg(feature = "providers")]
impl TtsProvider for ElevenLabsTts {
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        format: AudioFormat,
    ) -> ProviderFuture<'a, Result<Vec<AudioFrame>, VoiceError>> {
        let input = text.to_owned();
        Box::pin(async move {
            let payload = serde_json::to_vec(&json!({
                "text": input,
                "model_id": self.model_id,
            }))
            .map_err(|e| VoiceError::Serialization(e.to_string()))?;
            let url = format!(
                "{}/v1/text-to-speech/{}?output_format=pcm_24000",
                self.base_url, self.voice_id
            );
            let body = send_voice_http_with_retry("ElevenLabs TTS", &self.resilience, || {
                Ok(self
                    .client
                    .post(&url)
                    .header("xi-api-key", self.api_key.expose_secret())
                    .header("Content-Type", "application/json")
                    .body(payload.clone()))
            })
            .await?;
            let raw = AudioFrame::from_le_bytes(&body, AudioFormat::OPENAI_24K_MONO, 0)?;
            let converted = raw.convert(format)?;
            Ok(converted.chunk_20ms())
        })
    }
}

/// Configuration for [`VoiceAgentPipeline`].
#[derive(Clone, Debug)]
pub struct VoicePipelineConfig {
    /// Voice activity detection thresholds and hangover settings.
    pub vad: VadConfig,
    /// Sample rate/channels sent to the STT provider as RIFF WAV (`SPEECH_16K_MONO` by default).
    pub stt_format: AudioFormat,
    /// Optional BCP-47 language hint passed to STT.
    pub language: Option<String>,
    /// Text spoken back to the user if the agent pauses awaiting HITL approval.
    pub hitl_waiting_prompt: String,
}

impl Default for VoicePipelineConfig {
    fn default() -> Self {
        Self {
            vad: VadConfig::default(),
            stt_format: AudioFormat::SPEECH_16K_MONO,
            language: None,
            hitl_waiting_prompt: String::from(
                "This action requires operator approval before I can proceed.",
            ),
        }
    }
}

/// Result of one completed voice turn (`STT -> DurableAgentRunner -> TTS`).
#[derive(Clone, Debug)]
pub struct VoiceTurnResult {
    /// Deterministic run ID executed on the [`DurableAgentRunner`].
    pub run_id: String,
    /// Recognized user speech transcript.
    pub transcript: Transcript,
    /// Text spoken back via TTS.
    pub reply_text: String,
    /// Raw [`AgentTurnOutcome`] returned by the durable runner.
    pub outcome: AgentTurnOutcome,
    /// Synthesized PCM16 audio frames ready for playback.
    pub audio_frames: Vec<AudioFrame>,
}

/// Summary counters returned when [`VoiceAgentPipeline::run_session`] completes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct VoiceSessionStats {
    /// Total user utterances processed.
    pub turns_completed: usize,
    /// Total outgoing TTS audio frames transmitted.
    pub frames_sent: usize,
    /// Number of times user speech triggered barge-in cancellation.
    pub barge_ins: usize,
}

/// Turn-based Voice AI agent pipeline bridging audio transports to [`DurableAgentRunner`].
pub struct VoiceAgentPipeline<P, H, S, T>
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
    S: SttProvider + 'static,
    T: TtsProvider + 'static,
{
    config: VoicePipelineConfig,
    runner: Arc<DurableAgentRunner<P, H>>,
    stt: Arc<S>,
    tts: Arc<T>,
    barge_in: BargeInController,
    turn_counter: AtomicU64,
}

impl<P, H, S, T> VoiceAgentPipeline<P, H, S, T>
where
    P: LlmProvider + 'static,
    H: DurableHost + 'static,
    S: SttProvider + 'static,
    T: TtsProvider + 'static,
{
    /// Create a new turn-based voice agent pipeline sharing `runner`'s durable actor state.
    #[must_use]
    pub fn new(
        config: VoicePipelineConfig,
        runner: Arc<DurableAgentRunner<P, H>>,
        stt: Arc<S>,
        tts: Arc<T>,
    ) -> Self {
        Self {
            config,
            runner,
            stt,
            tts,
            barge_in: BargeInController::new(),
            turn_counter: AtomicU64::new(1),
        }
    }

    /// Access the shared [`BargeInController`] (for external interruption hooks or tests).
    #[must_use]
    pub const fn barge_in(&self) -> &BargeInController {
        &self.barge_in
    }

    /// Process one captured utterance (`frames`) through `STT -> DurableAgentRunner -> TTS`.
    pub async fn process_utterance(
        &self,
        session_id: &str,
        actor_key: &OmniKey,
        frames: &[AudioFrame],
        output_format: AudioFormat,
    ) -> Result<VoiceTurnResult, VoiceError> {
        let wav = encode_wav_pcm16(frames, self.config.stt_format)?;
        let transcript = self
            .stt
            .transcribe(&wav, self.config.language.as_deref())
            .await?;
        let turn_no = self.turn_counter.fetch_add(1, Ordering::AcqRel);
        let run_id = format!("voice:{session_id}:{turn_no}");
        let peer = ChannelPeer::web(session_id, actor_key.storage_key());
        let outcome = self
            .runner
            .start_or_resume(
                run_id.clone(),
                actor_key,
                peer,
                transcript.text.clone(),
                None,
            )
            .await?;
        let reply_text = match &outcome {
            AgentTurnOutcome::Completed { answer, .. } => answer.clone(),
            AgentTurnOutcome::AwaitingApproval { .. } => self.config.hitl_waiting_prompt.clone(),
            AgentTurnOutcome::BlockedByUnknown { step_id, .. } => {
                format!("Action {step_id} is paused awaiting reconciliation.")
            }
            AgentTurnOutcome::BudgetExceeded { .. } => {
                String::from("I reached my step or budget limit for this request.")
            }
            AgentTurnOutcome::GuardrailBlocked { reason, .. } => {
                format!("Request blocked by policy: {reason}")
            }
        };
        let audio_frames = if reply_text.is_empty() {
            Vec::new()
        } else {
            self.tts.synthesize(&reply_text, output_format).await?
        };
        Ok(VoiceTurnResult {
            run_id,
            transcript,
            reply_text,
            outcome,
            audio_frames,
        })
    }

    /// Drive a full bidirectional voice session over `transport` until EOF (`Ok(None)`),
    /// handling VAD utterance segmentation, barge-in cancellation, and silence flushing.
    pub async fn run_session<Tr: VoiceTransport>(
        &self,
        session_id: &str,
        actor_key: &OmniKey,
        transport: &mut Tr,
    ) -> Result<VoiceSessionStats, VoiceError> {
        let mut vad = VoiceActivityDetector::new(self.config.vad);
        let mut stats = VoiceSessionStats::default();
        let out_fmt = transport.format();

        while let Some(frame) = transport.recv_frame().await? {
            match vad.push_frame(frame) {
                VadEvent::Silence | VadEvent::SpeechActive => {}
                VadEvent::SpeechStart => {
                    if self.barge_in.trigger_barge_in() {
                        stats.barge_ins += 1;
                    }
                }
                VadEvent::SpeechEnd { frames } => {
                    let turn = self
                        .process_utterance(session_id, actor_key, &frames, out_fmt)
                        .await?;
                    stats.turns_completed += 1;
                    let guard = self.barge_in.begin_playback();
                    for out_frame in &turn.audio_frames {
                        if guard.is_cancelled() {
                            break;
                        }
                        transport.send_frame(out_frame).await?;
                        stats.frames_sent += 1;
                    }
                    drop(guard);
                    transport.flush_silence().await?;
                }
            }
        }

        if let Some(remaining) = vad.flush() {
            let turn = self
                .process_utterance(session_id, actor_key, &remaining, out_fmt)
                .await?;
            stats.turns_completed += 1;
            let guard = self.barge_in.begin_playback();
            for out_frame in &turn.audio_frames {
                if guard.is_cancelled() {
                    break;
                }
                transport.send_frame(out_frame).await?;
                stats.frames_sent += 1;
            }
            drop(guard);
            transport.flush_silence().await?;
        }

        Ok(stats)
    }
}
