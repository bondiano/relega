//! Bidirectional WebSocket PCM16 streaming clients for **`OpenAI` Realtime API** and
//! **Gemini Live API** wired directly to [`relega_agent::ToolRegistry`] and [`BargeInController`].

use futures_util::{SinkExt as _, StreamExt as _};
use relega_agent::{ToolContext, ToolRegistry};
use relega_omni::{ChannelPeer, OmniKey};
use secrecy::{ExposeSecret as _, SecretString};
use serde_json::{Value, json};
use tokio::net::TcpStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::{MaybeTlsStream, WebSocketStream, connect_async};

use crate::VoiceError;
use crate::audio::{AudioFormat, AudioFrame, decode_base64, encode_base64};
use crate::vad::BargeInController;

type WsStream = WebSocketStream<MaybeTlsStream<TcpStream>>;

/// Normalized event emitted by [`OpenAiRealtimeClient`] and [`GeminiLiveClient`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RealtimeEvent {
    /// Remote Realtime/Live session acknowledged setup.
    SessionReady {
        /// Server-assigned session identifier (empty if not provided).
        session_id: String,
    },
    /// Decoded PCM16 audio chunk from the assistant.
    AudioDelta(AudioFrame),
    /// Incremental assistant transcript text delta.
    TranscriptDelta(String),
    /// Server requested a function/tool call that was executed against [`ToolRegistry`].
    ToolCallExecuted {
        /// Provider call identifier.
        call_id: String,
        /// Registered tool name.
        name: String,
        /// Serialized tool output returned to the model.
        output: String,
    },
    /// Model turn finished emitting audio/text.
    ResponseDone,
    /// Assistant output was interrupted by user barge-in.
    Interrupted,
    /// Protocol or provider error message.
    Error(String),
}

/// Configuration for [`OpenAiRealtimeClient`].
#[derive(Clone)]
pub struct OpenAiRealtimeConfig {
    /// WebSocket endpoint URL (defaults to `wss://api.openai.com/v1/realtime?model=gpt-4o-realtime-preview`).
    pub url: String,
    /// `OpenAI` Bearer API key.
    pub api_key: SecretString,
    /// Assistant voice name (for example `"alloy"`, `"verse"`, `"ash"`).
    pub voice: String,
    /// System instructions sent in `session.update`.
    pub instructions: String,
    /// Shared durable actor key for tool executions.
    pub actor_key: OmniKey,
}

impl OpenAiRealtimeConfig {
    /// Build a default `OpenAI` Realtime configuration for `model`.
    #[must_use]
    pub fn new(api_key: impl Into<SecretString>, model: &str, actor_key: OmniKey) -> Self {
        Self {
            url: format!("wss://api.openai.com/v1/realtime?model={model}"),
            api_key: api_key.into(),
            voice: String::from("alloy"),
            instructions: String::from("You are a helpful Relega voice assistant."),
            actor_key,
        }
    }

    /// Override the WebSocket URL (for example a local mock server `ws://127.0.0.1:PORT/realtime`).
    #[must_use]
    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = url.into();
        self
    }

    /// Set the assistant voice name and system instructions.
    #[must_use]
    pub fn with_voice_and_instructions(
        mut self,
        voice: impl Into<String>,
        instructions: impl Into<String>,
    ) -> Self {
        self.voice = voice.into();
        self.instructions = instructions.into();
        self
    }
}

/// Bidirectional `OpenAI` Realtime API WebSocket client (24 kHz mono PCM16 + live `ToolRegistry` calls).
pub struct OpenAiRealtimeClient {
    ws: WsStream,
    tools: ToolRegistry,
    actor_key: OmniKey,
    barge_in: BargeInController,
    run_id: String,
    step_seq: u64,
    audio_ts_ms: u64,
}

impl OpenAiRealtimeClient {
    /// Connect to `OpenAI` Realtime, send `session.update` with all [`ToolRegistry`] schemas,
    /// and return a live streaming client.
    pub async fn connect(
        config: OpenAiRealtimeConfig,
        tools: ToolRegistry,
        barge_in: BargeInController,
    ) -> Result<Self, VoiceError> {
        let mut req = config
            .url
            .as_str()
            .into_client_request()
            .map_err(|e| VoiceError::Provider(format!("invalid Realtime URL: {e}")))?;
        let auth = HeaderValue::from_str(&format!("Bearer {}", config.api_key.expose_secret()))
            .map_err(|e| VoiceError::Provider(format!("invalid auth header: {e}")))?;
        req.headers_mut().insert("Authorization", auth);
        req.headers_mut()
            .insert("OpenAI-Beta", HeaderValue::from_static("realtime=v1"));

        let (mut ws, _) = connect_async(req)
            .await
            .map_err(|e| VoiceError::Provider(format!("OpenAI Realtime connect failed: {e}")))?;

        let tool_defs: Vec<Value> = tools
            .schemas()
            .into_iter()
            .map(|s| {
                json!({
                    "type": "function",
                    "name": s.name,
                    "description": s.description,
                    "parameters": s.parameters,
                })
            })
            .collect();

        let update = json!({
            "type": "session.update",
            "session": {
                "modalities": ["audio", "text"],
                "instructions": config.instructions,
                "voice": config.voice,
                "input_audio_format": "pcm16",
                "output_audio_format": "pcm16",
                "tools": tool_defs,
            }
        });
        ws.send(Message::Text(update.to_string().into()))
            .await
            .map_err(|e| VoiceError::Provider(format!("session.update send failed: {e}")))?;

        let run_id = format!("realtime:openai:{}", config.actor_key.storage_key());
        Ok(Self {
            ws,
            tools,
            actor_key: config.actor_key,
            barge_in,
            run_id,
            step_seq: 0,
            audio_ts_ms: 0,
        })
    }

    /// Stream one PCM16 [`AudioFrame`] (automatically resampled to 24 kHz mono) into the input buffer.
    pub async fn send_audio_frame(&mut self, frame: &AudioFrame) -> Result<(), VoiceError> {
        let converted = frame.convert(AudioFormat::OPENAI_24K_MONO)?;
        let b64 = encode_base64(&converted.to_le_bytes());
        let msg = json!({
            "type": "input_audio_buffer.append",
            "audio": b64,
        });
        self.ws
            .send(Message::Text(msg.to_string().into()))
            .await
            .map_err(|e| VoiceError::Provider(format!("audio append failed: {e}")))
    }

    /// Commit buffered input audio and request an assistant audio response.
    pub async fn commit_audio_and_respond(&mut self) -> Result<(), VoiceError> {
        self.ws
            .send(Message::Text(
                json!({ "type": "input_audio_buffer.commit" })
                    .to_string()
                    .into(),
            ))
            .await
            .map_err(|e| VoiceError::Provider(format!("audio commit failed: {e}")))?;
        self.ws
            .send(Message::Text(
                json!({ "type": "response.create" }).to_string().into(),
            ))
            .await
            .map_err(|e| VoiceError::Provider(format!("response.create failed: {e}")))
    }

    /// Trigger immediate barge-in cancellation (`response.cancel` + [`BargeInController`]).
    pub async fn cancel_response(&mut self) -> Result<(), VoiceError> {
        let _ = self.barge_in.trigger_barge_in();
        self.ws
            .send(Message::Text(
                json!({ "type": "response.cancel" }).to_string().into(),
            ))
            .await
            .map_err(|e| VoiceError::Provider(format!("response.cancel failed: {e}")))
    }

    /// Receive and process the next [`RealtimeEvent`], executing tool calls automatically via
    /// [`ToolRegistry`] and returning their results to the `OpenAI` Realtime session.
    pub async fn next_event(&mut self) -> Result<Option<RealtimeEvent>, VoiceError> {
        while let Some(frame) = self.ws.next().await {
            let msg = frame.map_err(|e| VoiceError::Provider(format!("Realtime WS error: {e}")))?;
            let text = match msg {
                Message::Text(t) => t.to_string(),
                Message::Binary(b) => String::from_utf8(b.to_vec())
                    .map_err(|e| VoiceError::Serialization(e.to_string()))?,
                Message::Close(_) => return Ok(None),
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
            };
            let ev: Value = serde_json::from_str(&text)
                .map_err(|e| VoiceError::Serialization(e.to_string()))?;
            let kind = ev.get("type").and_then(Value::as_str).unwrap_or("");
            match kind {
                "session.created" | "session.updated" => {
                    let id = ev["session"]["id"].as_str().unwrap_or("").to_owned();
                    return Ok(Some(RealtimeEvent::SessionReady { session_id: id }));
                }
                "response.audio.delta" => {
                    if let Some(delta) = ev.get("delta").and_then(Value::as_str) {
                        let pcm = decode_base64(delta)?;
                        let frame = AudioFrame::from_le_bytes(
                            &pcm,
                            AudioFormat::OPENAI_24K_MONO,
                            self.audio_ts_ms,
                        )?;
                        self.audio_ts_ms = self.audio_ts_ms.saturating_add(frame.duration_ms());
                        return Ok(Some(RealtimeEvent::AudioDelta(frame)));
                    }
                }
                "response.audio_transcript.delta" | "response.text.delta" => {
                    if let Some(delta) = ev.get("delta").and_then(Value::as_str) {
                        return Ok(Some(RealtimeEvent::TranscriptDelta(delta.to_owned())));
                    }
                }
                "input_audio_buffer.speech_started" => {
                    let _ = self.barge_in.trigger_barge_in();
                    return Ok(Some(RealtimeEvent::Interrupted));
                }
                "response.function_call_arguments.done" => {
                    let call_id = ev["call_id"].as_str().unwrap_or("").to_owned();
                    let name = ev["name"].as_str().unwrap_or("").to_owned();
                    let args_str = ev["arguments"].as_str().unwrap_or("{}");
                    let args: Value = serde_json::from_str(args_str).unwrap_or_else(|_| json!({}));
                    let output = self.execute_tool(&call_id, &name, args).await;
                    let item = json!({
                        "type": "conversation.item.create",
                        "item": {
                            "type": "function_call_output",
                            "call_id": call_id,
                            "output": output,
                        }
                    });
                    self.ws
                        .send(Message::Text(item.to_string().into()))
                        .await
                        .map_err(|e| {
                            VoiceError::Provider(format!("tool output send failed: {e}"))
                        })?;
                    self.ws
                        .send(Message::Text(
                            json!({ "type": "response.create" }).to_string().into(),
                        ))
                        .await
                        .map_err(|e| {
                            VoiceError::Provider(format!("response.create failed: {e}"))
                        })?;
                    return Ok(Some(RealtimeEvent::ToolCallExecuted {
                        call_id,
                        name,
                        output,
                    }));
                }
                "response.done" => return Ok(Some(RealtimeEvent::ResponseDone)),
                "error" => {
                    let msg = ev["error"]["message"]
                        .as_str()
                        .unwrap_or("realtime error")
                        .to_owned();
                    return Ok(Some(RealtimeEvent::Error(msg)));
                }
                _ => {}
            }
        }
        Ok(None)
    }

    async fn execute_tool(&mut self, call_id: &str, name: &str, args: Value) -> String {
        self.step_seq += 1;
        let ctx = ToolContext {
            run_id: self.run_id.clone(),
            step_id: format!("rt:{}:{call_id}", self.step_seq),
            actor_key: self.actor_key.clone(),
            peer: ChannelPeer::web(self.run_id.clone(), self.actor_key.storage_key()),
            traceparent: None,
            approval_audit: None,
        };
        let Some(tool) = self.tools.get(name) else {
            return format!("unknown tool `{name}`");
        };
        match tool.execute(&ctx, args).await {
            Ok(out) => out.content,
            Err(err) => format!("tool error: {}", err.message),
        }
    }
}

/// Configuration for [`GeminiLiveClient`].
#[derive(Clone)]
pub struct GeminiLiveConfig {
    /// Full WebSocket endpoint URL (defaults to Gemini Live `BidiGenerateContent` endpoint).
    pub url: String,
    /// Model identifier (for example `"models/gemini-2.5-flash-native-audio-preview"`).
    pub model: String,
    /// System instruction sent inside the initial `setup` frame.
    pub system_instruction: String,
    /// Shared durable actor key for tool executions.
    pub actor_key: OmniKey,
}

impl GeminiLiveConfig {
    /// Build a Gemini Live WebSocket configuration with `api_key` and `model`.
    #[must_use]
    pub fn new(api_key: &SecretString, model: impl Into<String>, actor_key: OmniKey) -> Self {
        let model_str = model.into();
        let url = format!(
            "wss://generativelanguage.googleapis.com/ws/google.ai.generativelanguage.v1beta.GenerativeService.BidiGenerateContent?key={}",
            api_key.expose_secret()
        );
        Self {
            url,
            model: model_str,
            system_instruction: String::from("You are a helpful Relega voice assistant."),
            actor_key,
        }
    }

    /// Override the WebSocket URL (for example a local mock server `ws://127.0.0.1:PORT/live`).
    #[must_use]
    pub fn with_url(mut self, url: impl Into<String>) -> Self {
        self.url = url.into();
        self
    }

    /// Override the system instruction.
    #[must_use]
    pub fn with_system_instruction(mut self, instruction: impl Into<String>) -> Self {
        self.system_instruction = instruction.into();
        self
    }
}

/// Bidirectional Gemini Live API WebSocket client (16 kHz input / 24 kHz output PCM16 + `ToolRegistry`).
pub struct GeminiLiveClient {
    ws: WsStream,
    tools: ToolRegistry,
    actor_key: OmniKey,
    barge_in: BargeInController,
    run_id: String,
    step_seq: u64,
    audio_ts_ms: u64,
}

impl GeminiLiveClient {
    /// Connect to Gemini Live, send the `setup` frame declaring `tools`, and return a live client.
    pub async fn connect(
        config: GeminiLiveConfig,
        tools: ToolRegistry,
        barge_in: BargeInController,
    ) -> Result<Self, VoiceError> {
        let (mut ws, _) = connect_async(config.url.as_str())
            .await
            .map_err(|e| VoiceError::Provider(format!("Gemini Live connect failed: {e}")))?;

        let declarations: Vec<Value> = tools
            .schemas()
            .into_iter()
            .map(|s| {
                json!({
                    "name": s.name,
                    "description": s.description,
                    "parameters": s.parameters,
                })
            })
            .collect();

        let setup = json!({
            "setup": {
                "model": config.model,
                "generationConfig": {
                    "responseModalities": ["AUDIO"]
                },
                "systemInstruction": {
                    "parts": [{ "text": config.system_instruction }]
                },
                "tools": [{ "functionDeclarations": declarations }]
            }
        });
        ws.send(Message::Text(setup.to_string().into()))
            .await
            .map_err(|e| VoiceError::Provider(format!("Gemini Live setup send failed: {e}")))?;

        let run_id = format!("realtime:gemini:{}", config.actor_key.storage_key());
        Ok(Self {
            ws,
            tools,
            actor_key: config.actor_key,
            barge_in,
            run_id,
            step_seq: 0,
            audio_ts_ms: 0,
        })
    }

    /// Stream one PCM16 [`AudioFrame`] (automatically resampled to 16 kHz mono) via `realtimeInput`.
    pub async fn send_audio_frame(&mut self, frame: &AudioFrame) -> Result<(), VoiceError> {
        let converted = frame.convert(AudioFormat::SPEECH_16K_MONO)?;
        let b64 = encode_base64(&converted.to_le_bytes());
        let msg = json!({
            "realtimeInput": {
                "mediaChunks": [{
                    "mimeType": "audio/pcm;rate=16000",
                    "data": b64,
                }]
            }
        });
        self.ws
            .send(Message::Text(msg.to_string().into()))
            .await
            .map_err(|e| VoiceError::Provider(format!("Gemini Live audio send failed: {e}")))
    }

    /// Receive and process the next [`RealtimeEvent`], executing Gemini `toolCall.functionCalls`
    /// through [`ToolRegistry`] automatically.
    pub async fn next_event(&mut self) -> Result<Option<RealtimeEvent>, VoiceError> {
        while let Some(frame) = self.ws.next().await {
            let msg =
                frame.map_err(|e| VoiceError::Provider(format!("Gemini Live WS error: {e}")))?;
            let text = match msg {
                Message::Text(t) => t.to_string(),
                Message::Binary(b) => String::from_utf8(b.to_vec())
                    .map_err(|e| VoiceError::Serialization(e.to_string()))?,
                Message::Close(_) => return Ok(None),
                Message::Ping(_) | Message::Pong(_) | Message::Frame(_) => continue,
            };
            let ev: Value = serde_json::from_str(&text)
                .map_err(|e| VoiceError::Serialization(e.to_string()))?;

            if ev.get("setupComplete").is_some() {
                return Ok(Some(RealtimeEvent::SessionReady {
                    session_id: String::new(),
                }));
            }

            if let Some(tool_call) = ev.get("toolCall")
                && let Some(calls) = tool_call.get("functionCalls").and_then(Value::as_array)
                && let Some(first) = calls.first()
            {
                let call_id = first["id"].as_str().unwrap_or("").to_owned();
                let name = first["name"].as_str().unwrap_or("").to_owned();
                let args = first.get("args").cloned().unwrap_or_else(|| json!({}));
                let output = self.execute_tool(&call_id, &name, args).await;
                let reply = json!({
                    "toolResponse": {
                        "functionResponses": [{
                            "id": call_id,
                            "name": name,
                            "response": { "output": output }
                        }]
                    }
                });
                self.ws
                    .send(Message::Text(reply.to_string().into()))
                    .await
                    .map_err(|e| {
                        VoiceError::Provider(format!("Gemini Live toolResponse send failed: {e}"))
                    })?;
                return Ok(Some(RealtimeEvent::ToolCallExecuted {
                    call_id,
                    name,
                    output,
                }));
            }

            if let Some(sc) = ev.get("serverContent") {
                if sc.get("interrupted").and_then(Value::as_bool) == Some(true) {
                    let _ = self.barge_in.trigger_barge_in();
                    return Ok(Some(RealtimeEvent::Interrupted));
                }
                if let Some(parts) = sc["modelTurn"]["parts"].as_array() {
                    for part in parts {
                        if let Some(data) = part["inlineData"]["data"].as_str() {
                            let pcm = decode_base64(data)?;
                            let frame = AudioFrame::from_le_bytes(
                                &pcm,
                                AudioFormat::OPENAI_24K_MONO,
                                self.audio_ts_ms,
                            )?;
                            self.audio_ts_ms = self.audio_ts_ms.saturating_add(frame.duration_ms());
                            return Ok(Some(RealtimeEvent::AudioDelta(frame)));
                        }
                        if let Some(t) = part.get("text").and_then(Value::as_str) {
                            return Ok(Some(RealtimeEvent::TranscriptDelta(t.to_owned())));
                        }
                    }
                }
                if sc.get("turnComplete").and_then(Value::as_bool) == Some(true) {
                    return Ok(Some(RealtimeEvent::ResponseDone));
                }
            }
        }
        Ok(None)
    }

    async fn execute_tool(&mut self, call_id: &str, name: &str, args: Value) -> String {
        self.step_seq += 1;
        let ctx = ToolContext {
            run_id: self.run_id.clone(),
            step_id: format!("glive:{}:{call_id}", self.step_seq),
            actor_key: self.actor_key.clone(),
            peer: ChannelPeer::web(self.run_id.clone(), self.actor_key.storage_key()),
            traceparent: None,
            approval_audit: None,
        };
        let Some(tool) = self.tools.get(name) else {
            return format!("unknown tool `{name}`");
        };
        match tool.execute(&ctx, args).await {
            Ok(out) => out.content,
            Err(err) => format!("tool error: {}", err.message),
        }
    }
}
