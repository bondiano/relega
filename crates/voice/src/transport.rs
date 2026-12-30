//! Pluggable [`VoiceTransport`] trait plus native bridges for Discord Voice
//! (`relega-discord-voice` AEAD RTP + DAVE E2EE) and pure-Rust WebRTC (`str0m`).

use std::future::Future;
#[cfg(feature = "webrtc")]
use std::net::SocketAddr;
#[cfg(feature = "webrtc")]
use std::num::NonZeroU32;
use std::pin::Pin;
#[cfg(feature = "webrtc")]
use std::time::Instant;

#[cfg(feature = "discord")]
use relega_discord_voice::{DaveMediaCipher, RtpPacket, UdpTransportCipher};
#[cfg(feature = "webrtc")]
use str0m::change::{SdpAnswer, SdpOffer, SdpPendingOffer};
#[cfg(feature = "webrtc")]
use str0m::format::{Codec, PayloadParams};
#[cfg(feature = "webrtc")]
use str0m::media::{Direction, Frequency, MediaKind, MediaTime, Mid};
#[cfg(feature = "webrtc")]
use str0m::net::{Protocol, Receive};
#[cfg(feature = "webrtc")]
use str0m::{Candidate, Event, Input, Output, Rtc};
use tokio::sync::mpsc;

use crate::VoiceError;
use crate::audio::{AudioCodec, AudioFormat, AudioFrame};

/// Boxed `Send` future used by [`VoiceTransport`].
pub type TransportFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// Bidirectional audio transport carrying decoded PCM16 [`AudioFrame`]s.
pub trait VoiceTransport: Send {
    /// Preferred native audio format of this transport.
    fn format(&self) -> AudioFormat;

    /// Receive the next incoming audio frame (`Ok(None)` signals clean end-of-stream).
    fn recv_frame(&mut self) -> TransportFuture<'_, Result<Option<AudioFrame>, VoiceError>>;

    /// Send one outgoing audio frame to the remote peer.
    fn send_frame(&mut self, frame: &AudioFrame) -> TransportFuture<'_, Result<(), VoiceError>>;

    /// Flush trailing silence frames after stopping playback (prevents Opus decoder interpolation clicks).
    fn flush_silence(&mut self) -> TransportFuture<'_, Result<(), VoiceError>> {
        Box::pin(async { Ok(()) })
    }
}

/// In-memory loopback [`VoiceTransport`] paired with [`InMemoryVoiceEndpoint`] for deterministic tests.
pub struct InMemoryVoiceTransport {
    format: AudioFormat,
    inbound: mpsc::UnboundedReceiver<AudioFrame>,
    outbound: mpsc::UnboundedSender<AudioFrame>,
}

/// Peer side of [`InMemoryVoiceTransport`] allowing tests to inject user speech and inspect bot audio.
pub struct InMemoryVoiceEndpoint {
    to_agent: mpsc::UnboundedSender<AudioFrame>,
    from_agent: mpsc::UnboundedReceiver<AudioFrame>,
}

impl InMemoryVoiceTransport {
    /// Create a connected `(transport, peer_endpoint)` pair operating in `format`.
    #[must_use]
    pub fn pair(format: AudioFormat) -> (Self, InMemoryVoiceEndpoint) {
        let (tx_in, rx_in) = mpsc::unbounded_channel();
        let (tx_out, rx_out) = mpsc::unbounded_channel();
        (
            Self {
                format,
                inbound: rx_in,
                outbound: tx_out,
            },
            InMemoryVoiceEndpoint {
                to_agent: tx_in,
                from_agent: rx_out,
            },
        )
    }
}

impl InMemoryVoiceEndpoint {
    /// Push a simulated user audio frame into the agent's transport.
    pub fn push_user_frame(&self, frame: AudioFrame) -> Result<(), VoiceError> {
        self.to_agent
            .send(frame)
            .map_err(|_| VoiceError::Transport(String::from("voice transport closed")))
    }

    /// Receive the next audio frame emitted by the agent (`None` once closed).
    pub async fn next_agent_frame(&mut self) -> Option<AudioFrame> {
        self.from_agent.recv().await
    }

    /// Drain all currently buffered agent audio frames without blocking.
    pub fn drain_agent_frames(&mut self) -> Vec<AudioFrame> {
        let mut out = Vec::new();
        while let Ok(frame) = self.from_agent.try_recv() {
            out.push(frame);
        }
        out
    }
}

impl VoiceTransport for InMemoryVoiceTransport {
    fn format(&self) -> AudioFormat {
        self.format
    }

    fn recv_frame(&mut self) -> TransportFuture<'_, Result<Option<AudioFrame>, VoiceError>> {
        Box::pin(async move { Ok(self.inbound.recv().await) })
    }

    fn send_frame(&mut self, frame: &AudioFrame) -> TransportFuture<'_, Result<(), VoiceError>> {
        let converted = frame.convert(self.format);
        Box::pin(async move {
            let f = converted?;
            self.outbound
                .send(f)
                .map_err(|_| VoiceError::Transport(String::from("voice peer closed")))
        })
    }
}

/// Bridge connecting `relega-voice` PCM16 audio frames to Discord Voice UDP packets
/// via `relega-discord-voice` AEAD RTP transport encryption and optional DAVE E2EE media cipher.
#[cfg(feature = "discord")]
pub struct DiscordVoiceBridge<C: AudioCodec> {
    codec: C,
    transport_cipher: UdpTransportCipher,
    dave_encryptor: Option<DaveMediaCipher>,
    dave_decryptor: Option<DaveMediaCipher>,
    format: AudioFormat,
}

#[cfg(feature = "discord")]
impl<C: AudioCodec> DiscordVoiceBridge<C> {
    /// Wrap a Discord [`UdpTransportCipher`] and [`AudioCodec`] (typically [`crate::OpusCodec::discord_stereo`]).
    #[must_use]
    pub const fn new(codec: C, transport_cipher: UdpTransportCipher) -> Self {
        Self {
            codec,
            transport_cipher,
            dave_encryptor: None,
            dave_decryptor: None,
            format: AudioFormat::DISCORD_48K_STEREO,
        }
    }

    /// Attach DAVE E2EE media ciphers (`encryptor` for outbound bot audio, `decryptor` for inbound peer audio).
    #[must_use]
    pub fn with_dave_ciphers(
        mut self,
        encryptor: DaveMediaCipher,
        decryptor: DaveMediaCipher,
    ) -> Self {
        self.dave_encryptor = Some(encryptor);
        self.dave_decryptor = Some(decryptor);
        self
    }

    /// Encode one PCM16 [`AudioFrame`] -> Opus (or configured codec) -> optional DAVE E2EE ->
    /// Discord AEAD RTP UDP packet.
    pub fn seal_audio_frame(&mut self, frame: &AudioFrame) -> Result<Vec<u8>, VoiceError> {
        let matched = frame.convert(self.format)?;
        let encoded = self.codec.encode(&matched)?;
        let payload = if let Some(ref mut dave) = self.dave_encryptor {
            dave.encrypt_opus(&encoded)
                .map_err(|e| VoiceError::Transport(format!("DAVE encrypt failed: {e}")))?
        } else {
            encoded
        };
        self.transport_cipher
            .seal_opus_frame(&payload)
            .map_err(|e| VoiceError::Transport(format!("RTP AEAD seal failed: {e}")))
    }

    /// Produce Discord's 5-frame encrypted Opus silence burst after stopping playback.
    pub fn seal_silence_burst(&mut self) -> Result<[Vec<u8>; 5], VoiceError> {
        self.transport_cipher
            .seal_silence_burst()
            .map_err(|e| VoiceError::Transport(format!("silence burst failed: {e}")))
    }

    /// Decrypt one Discord UDP packet -> optional DAVE E2EE unwrap -> decode to PCM16 [`AudioFrame`],
    /// returning both the decoded [`AudioFrame`] and the original [`RtpPacket`] header metadata.
    pub fn open_audio_packet(
        &mut self,
        packet: &[u8],
        output_format: AudioFormat,
        timestamp_ms: u64,
    ) -> Result<(AudioFrame, RtpPacket), VoiceError> {
        let rtp = self
            .transport_cipher
            .open_packet(packet)
            .map_err(|e| VoiceError::Transport(format!("RTP AEAD open failed: {e}")))?;
        let codec_bytes = if let Some(ref dave) = self.dave_decryptor {
            dave.decrypt_opus(&rtp.payload)
                .map_err(|e| VoiceError::Transport(format!("DAVE decrypt failed: {e}")))?
        } else {
            rtp.payload.clone()
        };
        let frame = self
            .codec
            .decode(&codec_bytes, output_format, timestamp_ms)?;
        Ok((frame, rtp))
    }
}

/// Pure-Rust Sans-I/O WebRTC audio bridge built on `str0m` (`rust-crypto`, zero C/FFI).
///
/// Handles SDP offer/answer negotiation, ICE/DTLS/SRTP packet pumping, and codec framing
/// for browser/WebRTC voice agents without spawning hidden background threads.
#[cfg(feature = "webrtc")]
pub struct WebRtcVoiceBridge<C: AudioCodec> {
    rtc: Rtc,
    codec: C,
    format: AudioFormat,
    local_addr: SocketAddr,
    audio_mid: Option<Mid>,
    connected: bool,
    rtp_time: u64,
}

/// Output of one Sans-I/O WebRTC poll step (`WebRtcVoiceBridge::poll_step`).
#[cfg(feature = "webrtc")]
pub struct WebRtcPollStep {
    /// Outbound UDP datagrams to send to remote peers.
    pub datagrams: Vec<(SocketAddr, Vec<u8>)>,
    /// Newly decoded incoming PCM16 audio frames.
    pub frames: Vec<AudioFrame>,
    /// Next wall-clock instant when [`WebRtcVoiceBridge::handle_timeout`] must be invoked.
    pub next_timeout: Instant,
}

#[cfg(feature = "webrtc")]
impl<C: AudioCodec> WebRtcVoiceBridge<C> {
    /// Create a WebRTC **offerer** adding a bidirectional `Audio` media line and returning
    /// `(bridge, sdp_offer_string, pending_offer)`.
    pub fn new_offerer(
        local_addr: SocketAddr,
        codec: C,
        format: AudioFormat,
        now: Instant,
    ) -> Result<(Self, String, SdpPendingOffer), VoiceError> {
        let mut rtc = Rtc::new(now);
        let cand = Candidate::host(local_addr, "udp")
            .map_err(|e| VoiceError::Transport(format!("invalid local ICE candidate: {e}")))?;
        rtc.add_local_candidate(cand);

        let mut change = rtc.sdp_api();
        let mid = change.add_media(MediaKind::Audio, Direction::SendRecv, None, None, None);
        let (offer, pending) = change
            .apply()
            .ok_or_else(|| VoiceError::Transport(String::from("failed to generate SDP offer")))?;
        let sdp = offer.to_sdp_string();
        Ok((
            Self {
                rtc,
                codec,
                format,
                local_addr,
                audio_mid: Some(mid),
                connected: false,
                rtp_time: 0,
            },
            sdp,
            pending,
        ))
    }

    /// Apply a remote SDP answer to an offerer bridge created with [`Self::new_offerer`].
    pub fn accept_answer(
        &mut self,
        pending: SdpPendingOffer,
        answer_sdp: &str,
    ) -> Result<(), VoiceError> {
        let answer = SdpAnswer::from_sdp_string(answer_sdp)
            .map_err(|e| VoiceError::Transport(format!("invalid SDP answer: {e}")))?;
        self.rtc
            .sdp_api()
            .accept_answer(pending, answer)
            .map_err(|e| VoiceError::Transport(format!("SDP accept_answer failed: {e}")))
    }

    /// Create a WebRTC **answerer** accepting a remote browser/peer SDP offer and returning
    /// `(bridge, sdp_answer_string)`.
    pub fn new_answerer(
        local_addr: SocketAddr,
        offer_sdp: &str,
        codec: C,
        format: AudioFormat,
        now: Instant,
    ) -> Result<(Self, String), VoiceError> {
        let mut rtc = Rtc::new(now);
        let cand = Candidate::host(local_addr, "udp")
            .map_err(|e| VoiceError::Transport(format!("invalid local ICE candidate: {e}")))?;
        rtc.add_local_candidate(cand);

        let offer = SdpOffer::from_sdp_string(offer_sdp)
            .map_err(|e| VoiceError::Transport(format!("invalid SDP offer: {e}")))?;
        let answer = rtc
            .sdp_api()
            .accept_offer(offer)
            .map_err(|e| VoiceError::Transport(format!("SDP accept_offer failed: {e}")))?;
        let sdp = answer.to_sdp_string();
        Ok((
            Self {
                rtc,
                codec,
                format,
                local_addr,
                audio_mid: None,
                connected: false,
                rtp_time: 0,
            },
            sdp,
        ))
    }

    /// Return `true` once ICE + DTLS has reached the `Connected` state.
    #[must_use]
    pub const fn is_connected(&self) -> bool {
        self.connected
    }

    /// Negotiated audio media ID (`Mid`) once available.
    #[must_use]
    pub const fn audio_mid(&self) -> Option<Mid> {
        self.audio_mid
    }

    /// Local UDP socket address advertised in ICE host candidates.
    #[must_use]
    pub const fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    /// Drain all pending `str0m` outputs until [`Output::Timeout`], returning outbound UDP
    /// datagrams, decoded incoming PCM16 [`AudioFrame`]s, and the next timeout instant.
    pub fn poll_step(
        &mut self,
        output_format: AudioFormat,
        timestamp_ms: u64,
    ) -> Result<WebRtcPollStep, VoiceError> {
        let mut datagrams = Vec::new();
        let mut frames = Vec::new();
        loop {
            match self
                .rtc
                .poll_output()
                .map_err(|e| VoiceError::Transport(format!("str0m poll_output failed: {e}")))?
            {
                Output::Timeout(next_timeout) => {
                    return Ok(WebRtcPollStep {
                        datagrams,
                        frames,
                        next_timeout,
                    });
                }
                Output::Transmit(tx) => {
                    datagrams.push((tx.destination, tx.contents.to_vec()));
                }
                Output::Event(ev) => match ev {
                    Event::Connected => {
                        self.connected = true;
                    }
                    Event::MediaAdded(added) => {
                        if added.kind == MediaKind::Audio {
                            self.audio_mid = Some(added.mid);
                        }
                    }
                    Event::MediaData(data) => {
                        if let Ok(frame) =
                            self.codec.decode(&data.data, output_format, timestamp_ms)
                        {
                            frames.push(frame);
                        }
                    }
                    _ => {}
                },
            }
        }
    }

    /// Feed a received UDP datagram into the Sans-I/O `str0m` engine.
    pub fn handle_datagram(
        &mut self,
        now: Instant,
        source: SocketAddr,
        destination: SocketAddr,
        data: &[u8],
    ) -> Result<(), VoiceError> {
        let recv = Receive::new(Protocol::Udp, source, destination, data)
            .map_err(|e| VoiceError::Transport(format!("invalid UDP datagram: {e}")))?;
        self.rtc
            .handle_input(Input::Receive(now, recv))
            .map_err(|e| VoiceError::Transport(format!("str0m handle_input failed: {e}")))
    }

    /// Feed a timer tick into the Sans-I/O `str0m` engine.
    pub fn handle_timeout(&mut self, now: Instant) -> Result<(), VoiceError> {
        self.rtc
            .handle_input(Input::Timeout(now))
            .map_err(|e| VoiceError::Transport(format!("str0m timeout failed: {e}")))
    }

    /// Encode and enqueue one PCM16 [`AudioFrame`] onto the negotiated WebRTC audio track.
    pub fn write_audio_frame(
        &mut self,
        now: Instant,
        frame: &AudioFrame,
    ) -> Result<(), VoiceError> {
        let mid = self
            .audio_mid
            .ok_or_else(|| VoiceError::Transport(String::from("audio track not yet negotiated")))?;
        let encoded = self.codec.encode(&frame.convert(self.format)?)?;
        let writer = self.rtc.writer(mid).ok_or_else(|| {
            VoiceError::Transport(String::from("WebRTC media writer unavailable"))
        })?;
        let pt = writer
            .payload_params()
            .find(|p| p.spec().codec == Codec::Opus)
            .or_else(|| writer.payload_params().next())
            .map(PayloadParams::pt)
            .ok_or_else(|| {
                VoiceError::Transport(String::from("no negotiated audio payload type"))
            })?;
        let freq = NonZeroU32::new(self.format.sample_rate)
            .map_or(Frequency::FORTY_EIGHT_KHZ, Frequency::from);
        let step = u64::try_from(frame.samples_per_channel()).unwrap_or(960);
        let media_time = MediaTime::new(self.rtp_time, freq);
        self.rtp_time = self.rtp_time.saturating_add(step);
        writer
            .write(pt, now, media_time, encoded)
            .map_err(|e| VoiceError::Transport(format!("WebRTC media write failed: {e}")))
    }
}
