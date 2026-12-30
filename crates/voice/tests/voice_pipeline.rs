//! Comprehensive deterministic tests for `relega-voice`:
//! - PCM16 resampling, WAV RIFF round-trip, and pure-Rust RFC 6716 Opus encode/decode
//! - Energy + ZCR VAD segmentation and `BargeInController` playback interruption
//! - `DiscordVoiceBridge` (Opus + DAVE E2EE + AEAD RTP round-trip + silence burst)
//! - `WebRtcVoiceBridge` (`str0m` pure-Rust SDP offer/answer + ICE/DTLS/SRTP loopback + audio transfer)
//! - `VoiceAgentPipeline` (`VAD -> STT -> DurableAgentRunner -> TTS`)
//! - `OpenAiRealtimeClient` & `GeminiLiveClient` over local mock WebSocket servers with live `ToolRegistry` calls

use std::f64::consts::PI;
use std::future::Future;
use std::net::SocketAddr;
use std::pin::Pin;
use std::slice;
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures_util::{SinkExt as _, StreamExt as _};
use pretty_assertions::assert_eq;
use relega_agent::{
    AgentConfig, AgentTool, ChatMessage, DurableAgentRunner, HttpResilienceConfig, LlmProvider,
    LlmRequest, LlmResponse, ProviderError, TokenUsage, ToolApprovalPolicy, ToolContext, ToolError,
    ToolFuture, ToolOutput, ToolRegistry, ToolSchema,
};
use relega_discord_voice::{DaveMediaCipher, UdpTransportCipher, VoiceTransportMode};
use relega_omni::{ChannelPeer, OmniKey};
use relega_storage::MemoryDurableHost;
use relega_voice::pipeline::{
    DeepgramStt, ElevenLabsTts, OpenAiTts, OpenAiWhisperStt, ProviderFuture,
};
use relega_voice::{
    AudioCodec as _, AudioFormat, AudioFrame, BargeInController, DiscordVoiceBridge,
    GeminiLiveClient, GeminiLiveConfig, InMemoryVoiceTransport, OpenAiRealtimeClient,
    OpenAiRealtimeConfig, OpusCodec, RealtimeEvent, SttProvider, Transcript, TtsProvider,
    VadConfig, VadEvent, VoiceActivityDetector, VoiceAgentPipeline, VoiceError,
    VoicePipelineConfig, WebRtcVoiceBridge, decode_wav_pcm16, encode_base64, encode_wav_pcm16,
};
use secrecy::SecretString;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio_tungstenite::accept_async;
use tokio_tungstenite::tungstenite::Message;

fn sine_frame(format: AudioFormat, freq_hz: f64, amp: f64, timestamp_ms: u64) -> AudioFrame {
    let n = format.frame_samples_20ms();
    let mut samples = Vec::with_capacity(n * usize::from(format.channels));
    for i in 0..n {
        #[expect(
            clippy::cast_precision_loss,
            clippy::cast_possible_truncation,
            reason = "small synthetic test waveform"
        )]
        let s = ((2.0 * PI * freq_hz * (i as f64) / f64::from(format.sample_rate)).sin()
            * amp
            * 32_767.0) as i16;
        for _ in 0..format.channels {
            samples.push(s);
        }
    }
    AudioFrame::new(samples, format.sample_rate, format.channels, timestamp_ms).expect("sine frame")
}

#[test]
fn audio_resample_wav_and_pure_rust_opus_roundtrip() {
    let stereo_48k = sine_frame(AudioFormat::DISCORD_48K_STEREO, 440.0, 0.5, 0);
    assert_eq!(stereo_48k.samples_per_channel(), 960);
    assert_eq!(stereo_48k.duration_ms(), 20);

    // Resample 48 kHz stereo -> 16 kHz mono -> WAV -> decode.
    let wav = encode_wav_pcm16(slice::from_ref(&stereo_48k), AudioFormat::SPEECH_16K_MONO)
        .expect("encode wav");
    let decoded = decode_wav_pcm16(&wav).expect("decode wav");
    assert_eq!(decoded.format(), AudioFormat::SPEECH_16K_MONO);
    assert_eq!(decoded.samples_per_channel(), 320);
    assert!(decoded.rms_energy() > 0.25);

    // Pure-Rust RFC 6716 Opus encode + decode round-trip!
    let mut opus = OpusCodec::discord_stereo().expect("opus codec");
    opus.set_bitrate_bps(64_000);
    let packet = opus.encode(&stereo_48k).expect("opus encode");
    assert!(!packet.is_empty());
    assert!(packet.len() < stereo_48k.to_le_bytes().len());
    let out = opus
        .decode(&packet, AudioFormat::DISCORD_48K_STEREO, 20)
        .expect("opus decode");
    assert_eq!(out.samples_per_channel(), 960);
    assert_eq!(out.channels, 2);
}

#[test]
fn vad_segments_utterances_and_barge_in_cancels_playback() {
    let cfg = VadConfig {
        energy_threshold: 0.05,
        max_zero_crossing_rate: 0.45,
        min_speech_frames: 2,
        silence_hangover_frames: 3,
    };
    let mut vad = VoiceActivityDetector::new(cfg);
    let silent = AudioFrame::silence_20ms(AudioFormat::SPEECH_16K_MONO, 0);
    let voice = sine_frame(AudioFormat::SPEECH_16K_MONO, 300.0, 0.4, 20);

    let barge = BargeInController::new();
    let guard = barge.begin_playback();
    assert!(!guard.is_cancelled());

    assert_eq!(vad.push_frame(silent.clone()), VadEvent::Silence);
    assert_eq!(vad.push_frame(voice.clone()), VadEvent::Silence); // 1st onset frame
    assert_eq!(vad.push_frame(voice.clone()), VadEvent::SpeechStart);
    assert!(barge.trigger_barge_in());
    assert!(guard.is_cancelled());

    assert_eq!(vad.push_frame(voice), VadEvent::SpeechActive);
    assert_eq!(vad.push_frame(silent.clone()), VadEvent::SpeechActive);
    assert_eq!(vad.push_frame(silent.clone()), VadEvent::SpeechActive);
    let VadEvent::SpeechEnd { frames } = vad.push_frame(silent) else {
        panic!("expected SpeechEnd after 3 hangover silence frames");
    };
    assert_eq!(frames.len(), 6);
}

#[test]
fn discord_voice_bridge_roundtrips_opus_dave_e2ee_and_aead_rtp() {
    let key = [0x42_u8; 32];
    let dave_key = [0x77_u8; 16];
    let mut sender = DiscordVoiceBridge::new(
        OpusCodec::discord_stereo().expect("sender opus"),
        UdpTransportCipher::new(VoiceTransportMode::AeadXChaCha20Poly1305RtpSize, key, 1001),
    )
    .with_dave_ciphers(
        DaveMediaCipher::new(dave_key),
        DaveMediaCipher::new(dave_key),
    );
    let mut receiver = DiscordVoiceBridge::new(
        OpusCodec::discord_stereo().expect("receiver opus"),
        UdpTransportCipher::new(VoiceTransportMode::AeadXChaCha20Poly1305RtpSize, key, 1001),
    )
    .with_dave_ciphers(
        DaveMediaCipher::new(dave_key),
        DaveMediaCipher::new(dave_key),
    );

    let frame = sine_frame(AudioFormat::DISCORD_48K_STEREO, 440.0, 0.35, 0);
    let wire = sender.seal_audio_frame(&frame).expect("seal discord voice");
    let (decoded, rtp) = receiver
        .open_audio_packet(&wire, AudioFormat::OPENAI_24K_MONO, 0)
        .expect("open discord voice");
    assert_eq!(rtp.ssrc, 1001);
    assert_eq!(decoded.format(), AudioFormat::OPENAI_24K_MONO);
    assert_eq!(decoded.samples_per_channel(), 480);

    let burst = sender.seal_silence_burst().expect("silence burst");
    assert_eq!(burst.len(), 5);
}

#[test]
fn webrtc_voice_bridge_completes_pure_rust_str0m_handshake_and_transfers_audio() {
    let addr_a: SocketAddr = "127.0.0.1:41001".parse().expect("addr a");
    let addr_b: SocketAddr = "127.0.0.1:41002".parse().expect("addr b");
    let mut now = Instant::now();

    let (mut offerer, offer_sdp, pending) = WebRtcVoiceBridge::new_offerer(
        addr_a,
        OpusCodec::webrtc_mono().expect("opus a"),
        AudioFormat::WEBRTC_48K_MONO,
        now,
    )
    .expect("offerer");
    let (mut answerer, answer_sdp) = WebRtcVoiceBridge::new_answerer(
        addr_b,
        &offer_sdp,
        OpusCodec::webrtc_mono().expect("opus b"),
        AudioFormat::WEBRTC_48K_MONO,
        now,
    )
    .expect("answerer");
    offerer
        .accept_answer(pending, &answer_sdp)
        .expect("accept answer");

    // Pump pure-Rust Sans-I/O ICE + DTLS handshake completely in memory!
    for _ in 0..80 {
        let step_a = offerer
            .poll_step(AudioFormat::WEBRTC_48K_MONO, 0)
            .expect("poll a");
        for (dst, bytes) in step_a.datagrams {
            answerer
                .handle_datagram(now, addr_a, dst, &bytes)
                .expect("b recv");
        }
        let step_b = answerer
            .poll_step(AudioFormat::WEBRTC_48K_MONO, 0)
            .expect("poll b");
        for (dst, bytes) in step_b.datagrams {
            offerer
                .handle_datagram(now, addr_b, dst, &bytes)
                .expect("a recv");
        }
        if offerer.is_connected() && answerer.is_connected() {
            break;
        }
        let next = step_a.next_timeout.min(step_b.next_timeout);
        now = next.max(now + Duration::from_millis(5));
        offerer.handle_timeout(now).expect("to a");
        answerer.handle_timeout(now).expect("to b");
    }
    assert!(
        offerer.is_connected(),
        "offerer must connect via str0m DTLS"
    );
    assert!(
        answerer.is_connected(),
        "answerer must connect via str0m DTLS"
    );

    // Send 8 Opus audio frames over SRTP from offerer to answerer, pumping str0m's pacer & jitter buffer.
    let mut received_frames = Vec::new();
    for i in 0_u64..8 {
        let frame = sine_frame(AudioFormat::WEBRTC_48K_MONO, 440.0, 0.4, i * 20);
        offerer
            .write_audio_frame(now, &frame)
            .expect("write webrtc audio");
        for _ in 0..4 {
            let step_a = offerer
                .poll_step(AudioFormat::WEBRTC_48K_MONO, i * 20)
                .expect("poll a audio");
            for (dst, bytes) in step_a.datagrams {
                answerer
                    .handle_datagram(now, addr_a, dst, &bytes)
                    .expect("b recv audio");
            }
            let step_b = answerer
                .poll_step(AudioFormat::WEBRTC_48K_MONO, i * 20)
                .expect("poll b audio");
            received_frames.extend(step_b.frames);
            for (dst, bytes) in step_b.datagrams {
                offerer
                    .handle_datagram(now, addr_b, dst, &bytes)
                    .expect("a recv rtcp");
            }
            now += Duration::from_millis(5);
            offerer.handle_timeout(now).expect("to a");
            answerer.handle_timeout(now).expect("to b");
        }
    }
    assert!(
        !received_frames.is_empty(),
        "answerer must decode SRTP Opus audio frames from offerer"
    );
}

struct StubLlm;

impl LlmProvider for StubLlm {
    fn complete<'a>(
        &'a self,
        req: LlmRequest,
    ) -> Pin<Box<dyn Future<Output = Result<LlmResponse, ProviderError>> + Send + 'a>> {
        let last_user = req
            .messages
            .iter()
            .rev()
            .find_map(|m| matches!(m, ChatMessage::User { .. }).then(|| m.text_content()))
            .unwrap_or_default();
        Box::pin(async move {
            Ok(LlmResponse {
                content: Some(format!("Heard: {last_user}")),
                reasoning: Vec::new(),
                tool_calls: Vec::new(),
                usage: TokenUsage {
                    input_tokens: 10,
                    output_tokens: 5,
                    estimated_cost_microdollars: 1,
                    ..TokenUsage::default()
                },
                finish_reason: Some(String::from("stop")),
            })
        })
    }
}

struct MockStt;

impl SttProvider for MockStt {
    fn transcribe<'a>(
        &'a self,
        wav_bytes: &'a [u8],
        language: Option<&'a str>,
    ) -> ProviderFuture<'a, Result<Transcript, VoiceError>> {
        let valid_wav = wav_bytes.starts_with(b"RIFF");
        let lang = language.map(str::to_owned);
        Box::pin(async move {
            assert!(valid_wav, "pipeline must send valid RIFF WAV to STT");
            Ok(Transcript {
                text: String::from("check order status"),
                language: lang,
                confidence: Some(0.98),
            })
        })
    }
}

struct MockTts;

impl TtsProvider for MockTts {
    fn synthesize<'a>(
        &'a self,
        text: &'a str,
        format: AudioFormat,
    ) -> ProviderFuture<'a, Result<Vec<AudioFrame>, VoiceError>> {
        let count = if text.contains("check order status") {
            3
        } else {
            1
        };
        Box::pin(async move {
            Ok((0..count)
                .map(|i| sine_frame(format, 520.0, 0.3, i * 20))
                .collect())
        })
    }
}

#[tokio::test]
async fn voice_agent_pipeline_executes_durable_agent_end_to_end() {
    let host = MemoryDurableHost::default();
    let runner = Arc::new(DurableAgentRunner::new(
        AgentConfig::new("voice-bot", "mock-llm"),
        Arc::new(StubLlm),
        ToolRegistry::new(),
        host,
    ));
    let pipeline = VoiceAgentPipeline::new(
        VoicePipelineConfig {
            vad: VadConfig {
                energy_threshold: 0.05,
                max_zero_crossing_rate: 0.45,
                min_speech_frames: 2,
                silence_hangover_frames: 2,
            },
            ..VoicePipelineConfig::default()
        },
        runner,
        Arc::new(MockStt),
        Arc::new(MockTts),
    );

    let (mut transport, mut peer) = InMemoryVoiceTransport::pair(AudioFormat::OPENAI_24K_MONO);
    let voice = sine_frame(AudioFormat::OPENAI_24K_MONO, 300.0, 0.5, 0);
    let silent = AudioFrame::silence_20ms(AudioFormat::OPENAI_24K_MONO, 40);

    peer.push_user_frame(voice.clone()).expect("v1");
    peer.push_user_frame(voice).expect("v2");
    peer.push_user_frame(silent.clone()).expect("s1");
    peer.push_user_frame(silent).expect("s2");

    // Close peer sender by dropping in background after pushing utterance? Keep receiver alive!
    let actor_key = OmniKey::per_channel(&ChannelPeer::web("room-1", "voice-user"));
    let session_task = tokio::spawn(async move {
        pipeline
            .run_session("sess-1", &actor_key, &mut transport)
            .await
    });

    let mut received = Vec::new();
    for _ in 0..3 {
        let f = peer.next_agent_frame().await.expect("agent tts frame");
        received.push(f);
    }
    assert_eq!(received.len(), 3);
    drop(peer); // closes transport cleanly

    let stats = session_task
        .await
        .expect("task join")
        .expect("session stats");
    assert_eq!(stats.turns_completed, 1);
    assert_eq!(stats.frames_sent, 3);
}

struct WeatherTool;

impl AgentTool for WeatherTool {
    fn schema(&self) -> ToolSchema {
        ToolSchema {
            name: String::from("get_weather"),
            description: String::from("Fetch weather for a city"),
            parameters: json!({
                "type": "object",
                "properties": { "city": { "type": "string" } },
                "required": ["city"]
            }),
            idempotent: true,
            approval: ToolApprovalPolicy::AutoApprove,
        }
    }

    fn execute<'a>(
        &'a self,
        _ctx: &'a ToolContext,
        args: Value,
    ) -> ToolFuture<'a, Result<ToolOutput, ToolError>> {
        Box::pin(async move {
            let city = args["city"].as_str().unwrap_or("unknown");
            Ok(ToolOutput::text(format!("{city}: 22C sunny")))
        })
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "end-to-end mock WS tests verifying both OpenAI Realtime and Gemini Live sessions with ToolRegistry execution"
)]
#[tokio::test]
async fn openai_realtime_and_gemini_live_clients_stream_audio_and_execute_tools() {
    let tools = ToolRegistry::new().register(WeatherTool);
    let actor_key = OmniKey::per_channel(&ChannelPeer::web("guild:42", "voice-user"));

    // 1. OpenAI Realtime loopback mock WS server.
    let oa_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind oa");
    let oa_addr = oa_listener.local_addr().expect("oa addr");
    let oa_server = tokio::spawn(async move {
        let (stream, _) = oa_listener.accept().await.expect("accept oa");
        let mut ws = accept_async(stream).await.expect("ws oa");
        // Expect session.update with our tool registered.
        let first = ws
            .next()
            .await
            .expect("msg")
            .expect("ok")
            .into_text()
            .expect("txt");
        assert!(first.contains("session.update") && first.contains("get_weather"));
        ws.send(Message::Text(
            json!({ "type": "session.created", "session": { "id": "sess_oa_1" } })
                .to_string()
                .into(),
        ))
        .await
        .expect("send created");

        // Receive input audio append + commit + response.create.
        let _ = ws.next().await;
        let _ = ws.next().await;
        let _ = ws.next().await;

        // Ask client to run `get_weather`.
        ws.send(Message::Text(
            json!({
                "type": "response.function_call_arguments.done",
                "call_id": "call_1",
                "name": "get_weather",
                "arguments": "{\"city\":\"Tokyo\"}"
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send tool call");

        // Expect function_call_output containing "Tokyo: 22C sunny".
        let tool_out = ws
            .next()
            .await
            .expect("out")
            .expect("ok")
            .into_text()
            .expect("txt");
        assert!(tool_out.contains("Tokyo: 22C sunny"), "got: {tool_out}");
        let _ = ws.next().await; // response.create

        // Stream PCM16 audio delta + response.done.
        let audio = sine_frame(AudioFormat::OPENAI_24K_MONO, 440.0, 0.25, 0);
        ws.send(Message::Text(
            json!({
                "type": "response.audio.delta",
                "delta": encode_base64(&audio.to_le_bytes())
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send audio delta");
        ws.send(Message::Text(
            json!({ "type": "response.done" }).to_string().into(),
        ))
        .await
        .expect("send done");
    });

    let oa_cfg = OpenAiRealtimeConfig::new(
        SecretString::from("test-key"),
        "gpt-4o-realtime-preview",
        actor_key.clone(),
    )
    .with_url(format!("ws://{oa_addr}/realtime"));
    let mut oa = OpenAiRealtimeClient::connect(oa_cfg, tools.clone(), BargeInController::new())
        .await
        .expect("connect oa");
    assert_eq!(
        oa.next_event().await.expect("ev1"),
        Some(RealtimeEvent::SessionReady {
            session_id: String::from("sess_oa_1")
        })
    );
    oa.send_audio_frame(&sine_frame(AudioFormat::DISCORD_48K_STEREO, 300.0, 0.3, 0))
        .await
        .expect("send audio");
    oa.commit_audio_and_respond().await.expect("commit");
    assert_eq!(
        oa.next_event().await.expect("ev2"),
        Some(RealtimeEvent::ToolCallExecuted {
            call_id: String::from("call_1"),
            name: String::from("get_weather"),
            output: String::from("Tokyo: 22C sunny"),
        })
    );
    assert!(matches!(
        oa.next_event().await.expect("ev3"),
        Some(RealtimeEvent::AudioDelta(f)) if f.format() == AudioFormat::OPENAI_24K_MONO
    ));
    assert_eq!(
        oa.next_event().await.expect("ev4"),
        Some(RealtimeEvent::ResponseDone)
    );
    oa_server.await.expect("oa server join");

    // 2. Gemini Live loopback mock WS server.
    let gl_listener = TcpListener::bind("127.0.0.1:0").await.expect("bind gl");
    let gl_addr = gl_listener.local_addr().expect("gl addr");
    let gl_server = tokio::spawn(async move {
        let (stream, _) = gl_listener.accept().await.expect("accept gl");
        let mut ws = accept_async(stream).await.expect("ws gl");
        let setup = ws
            .next()
            .await
            .expect("setup")
            .expect("ok")
            .into_text()
            .expect("txt");
        assert!(setup.contains("functionDeclarations") && setup.contains("get_weather"));
        ws.send(Message::Text(
            json!({ "setupComplete": {} }).to_string().into(),
        ))
        .await
        .expect("setupComplete");
        let _ = ws.next().await; // realtimeInput

        ws.send(Message::Text(
            json!({
                "toolCall": {
                    "functionCalls": [{
                        "id": "g_1",
                        "name": "get_weather",
                        "args": { "city": "Berlin" }
                    }]
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send gl toolCall");
        let resp = ws
            .next()
            .await
            .expect("resp")
            .expect("ok")
            .into_text()
            .expect("txt");
        assert!(resp.contains("Berlin: 22C sunny"), "got: {resp}");

        let audio = sine_frame(AudioFormat::OPENAI_24K_MONO, 330.0, 0.25, 0);
        ws.send(Message::Text(
            json!({
                "serverContent": {
                    "modelTurn": {
                        "parts": [{
                            "inlineData": {
                                "mimeType": "audio/pcm;rate=24000",
                                "data": encode_base64(&audio.to_le_bytes())
                            }
                        }]
                    }
                }
            })
            .to_string()
            .into(),
        ))
        .await
        .expect("send gl audio");
        ws.send(Message::Text(
            json!({ "serverContent": { "interrupted": true } })
                .to_string()
                .into(),
        ))
        .await
        .expect("send gl interrupted");
    });

    let gl_cfg = GeminiLiveConfig::new(
        &SecretString::from("test-gemini-key"),
        "models/gemini-2.5-flash-native-audio-preview",
        actor_key,
    )
    .with_url(format!("ws://{gl_addr}/live"));
    let mut gl = GeminiLiveClient::connect(gl_cfg, tools, BargeInController::new())
        .await
        .expect("connect gl");
    assert_eq!(
        gl.next_event().await.expect("gl1"),
        Some(RealtimeEvent::SessionReady {
            session_id: String::new()
        })
    );
    gl.send_audio_frame(&sine_frame(AudioFormat::DISCORD_48K_STEREO, 300.0, 0.3, 0))
        .await
        .expect("gl send audio");
    assert_eq!(
        gl.next_event().await.expect("gl2"),
        Some(RealtimeEvent::ToolCallExecuted {
            call_id: String::from("g_1"),
            name: String::from("get_weather"),
            output: String::from("Berlin: 22C sunny"),
        })
    );
    assert!(matches!(
        gl.next_event().await.expect("gl3"),
        Some(RealtimeEvent::AudioDelta(_))
    ));
    assert_eq!(
        gl.next_event().await.expect("gl4"),
        Some(RealtimeEvent::Interrupted)
    );
    gl_server.await.expect("gl server join");
}

#[tokio::test]
async fn voice_http_stt_tts_retry_on_429_503_and_respect_timeout() {
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

    type MockResponseQueue = Arc<Mutex<VecDeque<(&'static str, Vec<u8>)>>>;

    let listener = TcpListener::bind("127.0.0.1:0").await.expect("bind");
    let addr = listener.local_addr().expect("addr");
    let base_url = format!("http://{addr}");
    let hits = Arc::new(AtomicUsize::new(0));
    let pcm_sample: Vec<u8> = vec![0_u8; 960];
    let queue: MockResponseQueue = Arc::new(Mutex::new(VecDeque::from([
        ("HTTP/1.1 429 Too Many Requests\r\nRetry-After: 0.01\r\n", b"limit".to_vec()),
        ("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n", br#"{"text":"hello whisper"}"#.to_vec()),
        ("HTTP/1.1 503 Service Unavailable\r\n", b"busy".to_vec()),
        ("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n", br#"{"results":{"channels":[{"alternatives":[{"transcript":"hello deepgram","confidence":0.95}]}]}}"#.to_vec()),
        ("HTTP/1.1 502 Bad Gateway\r\n", b"gw".to_vec()),
        ("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n", pcm_sample.clone()),
        ("HTTP/1.1 529 Overloaded\r\n", b"overloaded".to_vec()),
        ("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\n", pcm_sample),
    ])));

    let hits_srv = Arc::clone(&hits);
    tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let next = queue.lock().expect("lock").pop_front();
            let Some((head, body)) = next else { break };
            hits_srv.fetch_add(1, Ordering::SeqCst);
            let mut buf = vec![0_u8; 16 * 1024];
            let _ = stream.read(&mut buf).await;
            let resp_head = format!(
                "{head}Content-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(resp_head.as_bytes()).await;
            let _ = stream.write_all(&body).await;
            let _ = stream.shutdown().await;
        }
    });

    let cfg = HttpResilienceConfig::default()
        .with_timeouts(
            Duration::from_secs(2),
            Duration::from_secs(5),
            Duration::from_secs(5),
        )
        .with_retries(2, Duration::from_millis(5), Duration::from_millis(20));

    let whisper = OpenAiWhisperStt::new(SecretString::from("k"))
        .with_base_url(&base_url)
        .with_resilience(cfg.clone());
    assert_eq!(
        whisper
            .transcribe(b"RIFF", None)
            .await
            .expect("whisper")
            .text,
        "hello whisper"
    );

    let deepgram = DeepgramStt::new(SecretString::from("k"))
        .with_base_url(&base_url)
        .with_resilience(cfg.clone());
    assert_eq!(
        deepgram
            .transcribe(b"RIFF", None)
            .await
            .expect("deepgram")
            .text,
        "hello deepgram"
    );

    let oai_tts = OpenAiTts::new(SecretString::from("k"))
        .with_base_url(&base_url)
        .with_resilience(cfg.clone());
    assert!(
        !oai_tts
            .synthesize("hi", AudioFormat::OPENAI_24K_MONO)
            .await
            .expect("oai tts")
            .is_empty()
    );

    let el_tts = ElevenLabsTts::new(SecretString::from("k"), "voice1")
        .with_base_url(&base_url)
        .with_resilience(cfg);
    assert!(
        !el_tts
            .synthesize("hi", AudioFormat::OPENAI_24K_MONO)
            .await
            .expect("elevenlabs tts")
            .is_empty()
    );

    assert_eq!(hits.load(Ordering::SeqCst), 8);
}
